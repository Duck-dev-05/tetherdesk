//! Persistent local media library, `library.json` culling sidecar,
//! and capture settings (`settings.json`) for TetherDesk.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cache::{ScannedPhotoEntry, shared_cache};
use crate::camera::exif::{ExifMetadata, ensure_jpeg_orientation, extract_exif_metadata};
use crate::camera::ptp::{default_capture_dir, extract_embedded_jpeg_bytes};
use crate::camera::types::now_epoch_ms;

const LIBRARY_INDEX_FILENAME: &str = "library.json";
const SETTINGS_FILENAME: &str = "settings.json";
const PREVIEW_CACHE_DIRNAME: &str = ".tetherdesk-cache";
const EXIF_HEADER_READ_BYTES: usize = 256 * 1024;
pub const DEFAULT_PAGE_LIMIT: usize = 120;
pub const MAX_PAGE_LIMIT: usize = 500;
/// Warn the user when available disk space on the capture/export volume drops below 500 MB.
pub const LOW_DISK_SPACE_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;

/// Controls how TetherDesk handles RAW + JPEG captures from the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TransferMode {
    /// Transfer every captured photograph (RAW + JPEG).
    #[default]
    All,
    /// When RAW and JPEG arrive together, transfer JPEG first for fast preview, then RAW.
    JpegFirst,
    /// Only transfer JPEG files; skip RAW (.NEF) files on camera for maximum speed.
    JpegOnly,
}

/// Persisted capture storage & transfer preferences shared between UI and camera backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSettings {
    pub capture_dir: String,
    #[serde(default)]
    pub transfer_mode: TransferMode,
    #[serde(default)]
    pub session_name: Option<String>,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            capture_dir: default_capture_dir().to_string_lossy().to_string(),
            transfer_mode: TransferMode::All,
            session_name: None,
        }
    }
}

impl CaptureSettings {
    /// Sanitize the optional session name into a safe single-segment folder name.
    pub fn sanitized_session_name(&self) -> Option<String> {
        let raw = self.session_name.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        let cleaned: String = raw
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                _ if c.is_control() => '_',
                _ => c,
            })
            .collect();
        let trimmed = cleaned.trim().trim_matches('.').to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    /// Resolve the active directory where new tethered captures should be saved.
    pub fn effective_capture_dir(&self) -> PathBuf {
        let base = if self.capture_dir.trim().is_empty() {
            default_capture_dir()
        } else {
            PathBuf::from(self.capture_dir.trim())
        };
        if let Some(session) = self.sanitized_session_name() {
            base.join(session)
        } else {
            base
        }
    }
}

/// Per-photo persisted culling metadata stored inside `library.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItemMetadata {
    pub rating: u8,
    pub flagged: bool,
    #[serde(default)]
    pub rejected: bool,
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryIndexFile {
    version: u32,
    items: BTreeMap<String, MediaItemMetadata>,
}

/// Verified photograph discovered on local disk with EXIF, preview, and persisted culling state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPhoto {
    pub id: String,
    pub filename: String,
    pub file_path: String,
    pub folder: String,
    pub format: String,
    pub file_size_bytes: u64,
    pub preview_path: Option<String>,
    pub preview_data_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub captured_at: Option<String>,
    pub camera_model: Option<String>,
    pub shutter_speed: Option<String>,
    pub aperture: Option<String>,
    pub iso: Option<String>,
    pub focal_length: Option<String>,
    pub lens_model: Option<String>,
    pub orientation: Option<u16>,
    pub rating: u8,
    pub flagged: bool,
    pub rejected: bool,
    pub modified_ms: u64,
}

/// Disk-wide culling and folder summary computed across all scanned entries in `root_dir`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCatalogSummary {
    pub total_count: usize,
    pub picked_count: usize,
    pub rejected_count: usize,
    pub four_plus_count: usize,
    pub picked_or_four_plus_count: usize,
    pub folder_counts: BTreeMap<String, usize>,
}

/// Paginated slice of saved photographs returned by `list_saved_photos_page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPhotoPage {
    pub items: Vec<SavedPhoto>,
    pub total_count: usize,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    #[serde(default)]
    pub summary: Option<MediaCatalogSummary>,
}

/// Shared runtime handle for capture settings, accessed by both Tauri commands and `UsbPtpFoundation`.
pub type SharedCaptureSettings = Arc<RwLock<CaptureSettings>>;

pub fn settings_file_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("TetherDesk")
            .join(SETTINGS_FILENAME);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join(".tetherdesk")
            .join(SETTINGS_FILENAME);
    }
    std::env::temp_dir()
        .join("TetherDesk")
        .join(SETTINGS_FILENAME)
}

pub fn load_capture_settings_from_path(path: &Path) -> CaptureSettings {
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(mut parsed) = serde_json::from_str::<CaptureSettings>(&raw) {
            if parsed.capture_dir.trim().is_empty() {
                parsed.capture_dir = default_capture_dir().to_string_lossy().to_string();
            }
            return parsed;
        }
    }
    CaptureSettings::default()
}

pub fn load_capture_settings() -> CaptureSettings {
    if let Some(db) = crate::db::shared_db() {
        if let Some(raw) = db.get_setting("capture_settings") {
            if let Ok(mut parsed) = serde_json::from_str::<CaptureSettings>(&raw) {
                if parsed.capture_dir.trim().is_empty() {
                    parsed.capture_dir = default_capture_dir().to_string_lossy().to_string();
                }
                return parsed;
            }
        }
        // One-time migration from legacy settings.json into SQLite
        let legacy = load_capture_settings_from_path(&settings_file_path());
        if let Ok(json) = serde_json::to_string(&legacy) {
            let _ = db.set_setting("capture_settings", &json);
        }
        return legacy;
    }
    load_capture_settings_from_path(&settings_file_path())
}

/// Verify real write permission in `dir` by creating and immediately removing a hidden probe file.
/// This reliably catches NTFS ACL read-only folders where `Permissions::readonly()` is false.
pub fn verify_directory_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(
        ".tetherdesk-write-check-{}-{}.tmp",
        std::process::id(),
        now_epoch_ms()
    ));
    match File::create(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!(
            "Capture folder is not writable (permission denied or read-only): {} ({})",
            dir.display(),
            e
        )),
    }
}

/// Non-destructive health check result for the currently configured capture destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePathStatus {
    pub path: String,
    pub exists: bool,
    pub writable: bool,
    pub free_bytes: Option<u64>,
    pub warning: Option<String>,
}

/// Inspect whether the configured capture destination still exists, is writable, and has
/// healthy free space — WITHOUT recreating a deleted or renamed folder.
pub fn check_capture_path_health(dir: &Path) -> CapturePathStatus {
    let path_str = dir.to_string_lossy().to_string();
    if dir.as_os_str().is_empty() {
        return CapturePathStatus {
            path: path_str,
            exists: false,
            writable: false,
            free_bytes: None,
            warning: Some("No capture save folder is configured. Choose a folder before shooting.".to_string()),
        };
    }

    if !dir.exists() {
        return CapturePathStatus {
            path: path_str.clone(),
            exists: false,
            writable: false,
            free_bytes: None,
            warning: Some(format!(
                "Save destination no longer exists (deleted, moved, or disconnected drive): {}. Choose a new folder before shooting.",
                path_str
            )),
        };
    }

    if !dir.is_dir() {
        return CapturePathStatus {
            path: path_str.clone(),
            exists: false,
            writable: false,
            free_bytes: None,
            warning: Some(format!(
                "Save destination is not a valid folder: {}. Choose another folder.",
                path_str
            )),
        };
    }

    if let Err(err) = verify_directory_writable(dir) {
        return CapturePathStatus {
            path: path_str,
            exists: true,
            writable: false,
            free_bytes: free_disk_space_bytes(dir),
            warning: Some(err),
        };
    }

    let free_bytes = free_disk_space_bytes(dir);
    let warning = match evaluate_disk_space_guard(dir, free_bytes, 1) {
        Ok(status) => status.low_space_warning,
        Err(err) => Some(err),
    };

    CapturePathStatus {
        path: path_str,
        exists: true,
        writable: true,
        free_bytes,
        warning,
    }
}

/// Validate a capture destination folder before saving it as the active default:
/// verifies volume availability (disconnected external drives), directory creation,
/// real write permissions, and available disk space.
pub fn validate_capture_destination(dir: &Path) -> Result<DiskSpaceStatus, String> {
    if dir.as_os_str().is_empty() {
        return Err("Capture folder path cannot be empty.".to_string());
    }
    let space_status = check_storage_ready(dir, 1)?;
    verify_directory_writable(dir)?;
    Ok(space_status)
}

pub fn save_capture_settings_to_path(
    settings_path: &Path,
    settings: &CaptureSettings,
) -> Result<CaptureSettings, String> {
    let trimmed_dir = settings.capture_dir.trim();
    let effective_dir = if trimmed_dir.is_empty() {
        default_capture_dir()
    } else {
        PathBuf::from(trimmed_dir)
    };

    // Strictly validate the destination (drive online, writable, disk space) before persisting.
    // Never silently substitute another folder if the requested path is invalid.
    validate_capture_destination(&effective_dir)?;

    let normalized = CaptureSettings {
        capture_dir: effective_dir.to_string_lossy().to_string(),
        transfer_mode: settings.transfer_mode,
        session_name: settings.sanitized_session_name(),
    };

    if let Some(session_dir) = normalized.sanitized_session_name() {
        let sub = effective_dir.join(session_dir);
        validate_capture_destination(&sub)?;
    }

    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create settings directory: {}", e))?;
    }

    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize capture settings: {}", e))?;
    atomic_write_text(settings_path, &json)?;
    Ok(normalized)
}

pub fn save_capture_settings(settings: &CaptureSettings) -> Result<CaptureSettings, String> {
    let saved = save_capture_settings_to_path(&settings_file_path(), settings)?;
    if let Some(db) = crate::db::shared_db() {
        if let Ok(json) = serde_json::to_string(&saved) {
            let _ = db.set_setting("capture_settings", &json);
        }
    }
    Ok(saved)
}

pub fn new_shared_capture_settings() -> SharedCaptureSettings {
    Arc::new(RwLock::new(load_capture_settings()))
}

fn atomic_write_text(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;

    let tmp = path.with_extension(format!("{}.tmp", now_epoch_ms()));
    {
        let mut file = File::create(&tmp)
            .map_err(|e| format!("Failed to create {}: {}", tmp.display(), e))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
        let _ = file.sync_all();
    }

    // Retry rename briefly in case Windows Defender / Search Indexer holds a transient read lock.
    let retry_delays_ms = [50u64, 100, 200];
    let mut last_err = None;
    for (idx, &delay) in std::iter::once(&0u64).chain(retry_delays_ms.iter()).enumerate() {
        if idx > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }

    let _ = fs::remove_file(&tmp);
    Err(format!(
        "Failed to replace {}: {}",
        path.display(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn library_index_path(root_dir: &Path) -> PathBuf {
    root_dir.join(LIBRARY_INDEX_FILENAME)
}

fn load_library_index(root_dir: &Path) -> LibraryIndexFile {
    let path = library_index_path(root_dir);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<LibraryIndexFile>(&raw) {
            return parsed;
        }
    }
    LibraryIndexFile {
        version: 1,
        items: BTreeMap::new(),
    }
}

fn save_library_index(root_dir: &Path, index: &LibraryIndexFile) -> Result<(), String> {
    fs::create_dir_all(root_dir)
        .map_err(|e| format!("Failed to create library directory: {}", e))?;
    let json = serde_json::to_string_pretty(index)
        .map_err(|e| format!("Failed to serialize library index: {}", e))?;
    atomic_write_text(&library_index_path(root_dir), &json)
}

fn metadata_key_for_path(root_dir: &Path, file_path: &Path) -> String {
    if let Ok(rel) = file_path.strip_prefix(root_dir) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string()
    }
}

fn is_supported_photo_filename(path: &Path) -> Option<&'static str> {
    // Skip hidden temporary `.part` / `.tmp` files
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('.'))
    {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_uppercase();
    match ext.as_str() {
        "NEF" => Some("NEF"),
        "CR2" => Some("CR2"),
        "CR3" => Some("CR3"),
        "ARW" => Some("ARW"),
        "DNG" => Some("DNG"),
        "RAF" => Some("RAF"),
        "JPG" | "JPEG" => Some("JPEG"),
        "TIF" | "TIFF" => Some("TIFF"),
        _ => None,
    }
}

fn format_modified_fallback(modified_ms: u64) -> String {
    // Simple fallback ISO-like timestamp if EXIF DateTimeOriginal is absent
    let secs = (modified_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, hh, mm, ss)
}

/// Howard Hinnant's civil-from-days algorithm (UTC).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn cache_file_path(
    root_dir: &Path,
    file_path: &Path,
    modified_ms: u64,
    file_size_bytes: u64,
    orientation: Option<u16>,
) -> PathBuf {
    let key = metadata_key_for_path(root_dir, file_path);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    modified_ms.hash(&mut hasher);
    file_size_bytes.hash(&mut hasher);
    orientation.unwrap_or(1).hash(&mut hasher);
    let hash = hasher.finish();
    root_dir
        .join(PREVIEW_CACHE_DIRNAME)
        .join(format!("{:016x}.jpg", hash))
}

/// Fast header-only EXIF read (first 128 KB) so scanning 500+ RAW files avoids
/// reading multi-megabyte image payloads into memory.
pub fn read_exif_from_file(path: &Path) -> ExifMetadata {
    let Ok(mut file) = File::open(path) else {
        return ExifMetadata::default();
    };
    let mut buf = vec![0u8; EXIF_HEADER_READ_BYTES];
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => break,
        }
    }
    buf.truncate(total);
    extract_exif_metadata(&buf)
}

/// Cache a JPEG preview on disk from an already-loaded image payload (used during live
/// tethered capture so both Studio and subsequent startups hit disk cache with zero base64).
pub fn cache_preview_from_bytes(
    root_dir: &Path,
    saved_path: &Path,
    format_label: &str,
    payload: &[u8],
    orientation: Option<u16>,
) -> Option<PathBuf> {
    if format_label == "JPEG" {
        return Some(saved_path.to_path_buf());
    }
    let meta = fs::metadata(saved_path).ok()?;
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let cache_path = cache_file_path(root_dir, saved_path, modified_ms, meta.len(), orientation);
    if cache_path.is_file() {
        return Some(cache_path);
    }
    let jpg_bytes = extract_embedded_jpeg_bytes(payload, format_label)?;
    let oriented_bytes = ensure_jpeg_orientation(jpg_bytes, orientation);
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = cache_path.with_extension(format!("{}.tmp", now_epoch_ms()));
    if fs::write(&tmp, &oriented_bytes).is_ok() && fs::rename(&tmp, &cache_path).is_ok() {
        Some(cache_path)
    } else {
        let _ = fs::remove_file(&tmp);
        None
    }
}

/// Resolve a fast disk-backed JPEG preview path for a saved photo:
/// - `.JPG`/`.JPEG` files are served directly via Tauri `asset://` with zero copying.
/// - RAW files (`.NEF`/`.CR2`/`.CR3`/`.ARW`/`.TIFF`) extract their embedded JPEG once
///   into `<root_dir>/.tetherdesk-cache/<hash>.jpg` (with EXIF orientation preserved)
///   and hit the cache on all future startups.
pub fn ensure_cached_preview(
    root_dir: &Path,
    file_path: &Path,
    format_label: &str,
    modified_ms: u64,
    file_size_bytes: u64,
    orientation: Option<u16>,
) -> Option<PathBuf> {
    if format_label == "JPEG" {
        return Some(file_path.to_path_buf());
    }
    let cache_path = cache_file_path(
        root_dir,
        file_path,
        modified_ms,
        file_size_bytes,
        orientation,
    );
    if cache_path.is_file() {
        return Some(cache_path);
    }
    let bytes = fs::read(file_path).ok()?;
    let jpg_bytes = extract_embedded_jpeg_bytes(&bytes, format_label)?;
    let oriented_bytes = ensure_jpeg_orientation(jpg_bytes, orientation);
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = cache_path.with_extension(format!("{}.tmp", now_epoch_ms()));
    if fs::write(&tmp, &oriented_bytes).is_ok() && fs::rename(&tmp, &cache_path).is_ok() {
        Some(cache_path)
    } else {
        let _ = fs::remove_file(&tmp);
        None
    }
}

/// Scan the configured capture directory (and immediate session subfolders) and return
/// a paginated slice of saved photos without capping total library size.
///
/// Only the requested `[offset .. offset + limit)` window incurs EXIF header reads and
/// preview cache generation, keeping multi-thousand-shot libraries fast and responsive.
pub fn list_saved_photos_page(
    root_dir: &Path,
    offset: usize,
    limit: usize,
) -> Result<SavedPhotoPage, String> {
    let effective_limit = limit.max(1);
    if !root_dir.exists() {
        return Ok(SavedPhotoPage {
            items: Vec::new(),
            total_count: 0,
            offset: 0,
            limit: effective_limit,
            has_more: false,
            summary: Some(MediaCatalogSummary::default()),
        });
    }

    let cache = shared_cache();

    // Use Moka L1 directory scan cache on paginated follow-up requests (`offset > 0`).
    // Fresh scans (`offset == 0`) always refresh the directory entry list and repopulate Moka.
    let entries: Arc<Vec<ScannedPhotoEntry>> = if offset > 0 {
        if let Some(cached_entries) = cache.get_dir_entries(root_dir) {
            cached_entries
        } else {
            let scanned = Arc::new(scan_sorted_photo_entries(root_dir)?);
            cache.put_dir_entries(root_dir.to_path_buf(), Arc::clone(&scanned));
            scanned
        }
    } else {
        let scanned = Arc::new(scan_sorted_photo_entries(root_dir)?);
        cache.put_dir_entries(root_dir.to_path_buf(), Arc::clone(&scanned));
        scanned
    };

    let total_count = entries.len();
    let start = offset.min(total_count);
    let end = start.saturating_add(effective_limit).min(total_count);
    let has_more = end < total_count;

    let index = load_library_index(root_dir);
    let catalog_summary = compute_catalog_summary(root_dir, &entries, &index);

    if start >= end {
        return Ok(SavedPhotoPage {
            items: Vec::new(),
            total_count,
            offset: start,
            limit: effective_limit,
            has_more: false,
            summary: Some(catalog_summary),
        });
    }

    let db = crate::db::shared_db();
    let root_dir_str = root_dir.to_string_lossy().to_string();
    let page_slice = &entries[start..end];
    let mut photos = Vec::with_capacity(page_slice.len());

    for entry in page_slice {
        let path = &entry.path;
        let default_folder = &entry.default_folder;
        let fmt = entry.format;
        let file_size_bytes = entry.file_size_bytes;
        let modified_ms = entry.modified_ms;

        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("UNKNOWN")
            .to_string();
        let key = metadata_key_for_path(root_dir, path);
        let file_path_str = path.to_string_lossy().to_string();
        let saved_meta = index.items.get(&key);

        // L1 Fast path: Moka in-memory cache hit (sub-microsecond, zero SQLite or disk I/O).
        if let Some(moka_photo) = cache.get_photo(&file_path_str, file_size_bytes, modified_ms) {
            photos.push(moka_photo);
            continue;
        }

        // L2 Fast path: SQLite catalog cache hit avoids re-reading 128 KB EXIF headers from disk.
        if let Some(ref db_handle) = db {
            if let Some(mut cached) =
                db_handle.get_cached_photo(&file_path_str, file_size_bytes, modified_ms)
            {
                let preview_valid = cached
                    .preview_path
                    .as_deref()
                    .map(|p| Path::new(p).is_file())
                    .unwrap_or(true);
                if preview_valid {
                    if let Some(m) = saved_meta {
                        if cached.rating == 0 && !cached.flagged && !cached.rejected {
                            cached.rating = m.rating.min(5);
                            cached.flagged = m.flagged;
                            cached.rejected = m.rejected;
                        }
                        if let Some(ref f) = m.folder {
                            if !f.trim().is_empty() {
                                cached.folder = f.clone();
                            }
                        }
                    }
                    cache.put_photo(&cached);
                    photos.push(cached);
                    continue;
                }
            }
        }

        // L3 Fallback: read 128 KB EXIF header + ensure cached JPEG preview, then populate L2 & L1.
        let exif = read_exif_from_file(path);
        let preview_path = cache
            .get_preview_path(&file_path_str, file_size_bytes, modified_ms)
            .filter(|p| Path::new(p).is_file())
            .or_else(|| {
                let resolved = ensure_cached_preview(
                    root_dir,
                    path,
                    fmt,
                    modified_ms,
                    file_size_bytes,
                    exif.orientation,
                )
                .map(|p| p.to_string_lossy().to_string());
                if let Some(ref p) = resolved {
                    cache.put_preview_path(&file_path_str, file_size_bytes, modified_ms, p.clone());
                }
                resolved
            });

        let folder = saved_meta
            .and_then(|m| m.folder.clone())
            .filter(|f| !f.trim().is_empty())
            .unwrap_or_else(|| default_folder.clone());

        let captured_at = exif
            .captured_at
            .or_else(|| (modified_ms > 0).then(|| format_modified_fallback(modified_ms)));

        let photo = SavedPhoto {
            id: format!("disk:{}", key),
            filename,
            file_path: file_path_str,
            folder,
            format: fmt.to_string(),
            file_size_bytes,
            preview_path,
            preview_data_url: None,
            width: exif.width,
            height: exif.height,
            captured_at,
            camera_model: exif.camera_model,
            shutter_speed: exif.shutter_speed,
            aperture: exif.aperture,
            iso: exif.iso,
            focal_length: exif.focal_length,
            lens_model: exif.lens_model,
            orientation: exif.orientation,
            rating: saved_meta.map(|m| m.rating.min(5)).unwrap_or(0),
            flagged: saved_meta.map(|m| m.flagged).unwrap_or(false),
            rejected: saved_meta.map(|m| m.rejected).unwrap_or(false),
            modified_ms,
        };

        if let Some(ref db_handle) = db {
            let _ = db_handle.upsert_photo(&root_dir_str, &key, &photo);
        }
        cache.put_photo(&photo);

        photos.push(photo);
    }

    Ok(SavedPhotoPage {
        items: photos,
        total_count,
        offset: start,
        limit: effective_limit,
        has_more,
        summary: Some(catalog_summary),
    })
}

fn compute_catalog_summary(
    root_dir: &Path,
    entries: &[ScannedPhotoEntry],
    index: &LibraryIndexFile,
) -> MediaCatalogSummary {
    let mut picked_count = 0usize;
    let mut rejected_count = 0usize;
    let mut four_plus_count = 0usize;
    let mut picked_or_four_plus_count = 0usize;
    let mut folder_counts: BTreeMap<String, usize> = BTreeMap::new();

    for entry in entries {
        let key = metadata_key_for_path(root_dir, &entry.path);
        let meta = index.items.get(&key);
        let flagged = meta.is_some_and(|m| m.flagged);
        let rejected = meta.is_some_and(|m| m.rejected);
        let rating = meta.map(|m| m.rating.min(5)).unwrap_or(0);
        let folder = meta
            .and_then(|m| m.folder.as_deref())
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .unwrap_or(&entry.default_folder)
            .to_string();

        if flagged {
            picked_count += 1;
        }
        if rejected {
            rejected_count += 1;
        }
        if rating >= 4 {
            four_plus_count += 1;
        }
        if flagged || rating >= 4 {
            picked_or_four_plus_count += 1;
        }
        *folder_counts.entry(folder).or_insert(0) += 1;
    }

    MediaCatalogSummary {
        total_count: entries.len(),
        picked_count,
        rejected_count,
        four_plus_count,
        picked_or_four_plus_count,
        folder_counts,
    }
}

/// Resolve all file paths across the entire disk capture catalog matching an export criteria
/// (`"picked"`, `"four_plus"`, or `"picked_or_4plus"`), regardless of client pagination.
pub fn resolve_export_paths_for_criteria(
    root_dir: &Path,
    criteria: &str,
) -> Result<Vec<String>, String> {
    if !root_dir.exists() {
        return Ok(Vec::new());
    }
    let cache = shared_cache();
    let entries = if let Some(cached) = cache.get_dir_entries(root_dir) {
        cached
    } else {
        let scanned = Arc::new(scan_sorted_photo_entries(root_dir)?);
        cache.put_dir_entries(root_dir.to_path_buf(), Arc::clone(&scanned));
        scanned
    };
    let index = load_library_index(root_dir);
    let mut matched = Vec::new();

    for entry in entries.iter() {
        let key = metadata_key_for_path(root_dir, &entry.path);
        let Some(meta) = index.items.get(&key) else {
            continue;
        };
        let rating = meta.rating.min(5);
        let keep = match criteria {
            "picked" => meta.flagged,
            "four_plus" => rating >= 4,
            _ => meta.flagged || rating >= 4,
        };
        if keep {
            matched.push(entry.path.to_string_lossy().to_string());
        }
    }

    Ok(matched)
}

fn scan_sorted_photo_entries(root_dir: &Path) -> Result<Vec<ScannedPhotoEntry>, String> {
    let mut entries: Vec<ScannedPhotoEntry> = Vec::new();

    let read_dir = fs::read_dir(root_dir)
        .map_err(|e| format!("Failed to read capture directory {}: {}", root_dir.display(), e))?;

    for entry in read_dir.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if meta.is_file() {
            if let Some(fmt) = is_supported_photo_filename(&path) {
                let modified_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                entries.push(ScannedPhotoEntry {
                    path,
                    default_folder: "Session Captures".to_string(),
                    format: fmt,
                    file_size_bytes: meta.len(),
                    modified_ms,
                });
            }
        } else if meta.is_dir() {
            let folder_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Session Captures")
                .to_string();
            if folder_name.starts_with('.') || folder_name.eq_ignore_ascii_case("Exports") {
                continue;
            }
            if let Ok(sub_dir) = fs::read_dir(&path) {
                for sub_entry in sub_dir.flatten() {
                    let Ok(sub_meta) = sub_entry.metadata() else {
                        continue;
                    };
                    if !sub_meta.is_file() {
                        continue;
                    }
                    let sub_path = sub_entry.path();
                    if let Some(fmt) = is_supported_photo_filename(&sub_path) {
                        let modified_ms = sub_meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        entries.push(ScannedPhotoEntry {
                            path: sub_path,
                            default_folder: folder_name.clone(),
                            format: fmt,
                            file_size_bytes: sub_meta.len(),
                            modified_ms,
                        });
                    }
                }
            }
        }
    }

    // Sort newest first by modification time, then filename descending.
    entries.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.path.cmp(&a.path))
    });
    Ok(entries)
}

/// Scan the configured capture directory (and immediate session subfolders) for all saved photos.
pub fn list_saved_photos(root_dir: &Path) -> Result<Vec<SavedPhoto>, String> {
    list_saved_photos_page(root_dir, 0, usize::MAX).map(|page| page.items)
}

/// Immediately index a newly transferred tethered photo into the SQLite `photo_catalog`
/// so it is durably recorded without waiting for the next directory scan.
pub fn index_transferred_photo_in_db(
    root_dir: &Path,
    photo: &crate::camera::types::TransferredPhoto,
) {
    let Some(db) = crate::db::shared_db() else {
        return;
    };
    let path = Path::new(&photo.file_path);
    let modified_ms = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or_else(now_epoch_ms);
    let key = metadata_key_for_path(root_dir, path);
    let saved = SavedPhoto {
        id: format!("disk:{}", key),
        filename: photo.filename.clone(),
        file_path: photo.file_path.clone(),
        folder: photo
            .folder
            .clone()
            .filter(|f| !f.trim().is_empty())
            .unwrap_or_else(|| "Session Captures".to_string()),
        format: photo.format.clone(),
        file_size_bytes: photo.file_size_bytes,
        preview_path: photo.preview_path.clone(),
        preview_data_url: None,
        width: photo.width,
        height: photo.height,
        captured_at: photo.captured_at.clone(),
        camera_model: photo.camera_model.clone(),
        shutter_speed: photo.shutter_speed.clone(),
        aperture: photo.aperture.clone(),
        iso: photo.iso.clone(),
        focal_length: photo.focal_length.clone(),
        lens_model: photo.lens_model.clone(),
        orientation: photo.orientation,
        rating: 0,
        flagged: false,
        rejected: false,
        modified_ms,
    };
    let _ = db.upsert_photo(&root_dir.to_string_lossy(), &key, &saved);
    let cache = shared_cache();
    cache.put_photo(&saved);
    cache.invalidate_dir(root_dir);
}

/// Persist rating, pick/reject flags, and optional folder label for a saved photo inside `library.json`.
pub fn save_media_metadata(
    root_dir: &Path,
    file_path: &Path,
    rating: u8,
    flagged: bool,
    rejected: bool,
    folder: Option<String>,
) -> Result<(), String> {
    let mut index = load_library_index(root_dir);
    let key = metadata_key_for_path(root_dir, file_path);
    if key.is_empty() {
        return Err("Invalid photo file path.".to_string());
    }
    let clean_folder = folder.and_then(|f| {
        let t = f.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    });

    let file_path_str = file_path.to_string_lossy();
    shared_cache().update_photo_culling(
        &file_path_str,
        rating.min(5),
        flagged,
        rejected,
        clean_folder.as_deref(),
    );
    if let Some(db) = crate::db::shared_db() {
        let _ = db.update_photo_culling(
            &file_path_str,
            rating.min(5),
            flagged,
            rejected,
            clean_folder.as_deref(),
        );
    }

    if rating == 0 && !flagged && !rejected && clean_folder.is_none() {
        index.items.remove(&key);
    } else {
        index.items.insert(
            key,
            MediaItemMetadata {
                rating: rating.min(5),
                flagged,
                rejected,
                folder: clean_folder,
            },
        );
    }
    save_library_index(root_dir, &index)
}

/// Delete a saved photo from disk (moving to Windows Recycle Bin when requested)
/// and clean up its `library.json` metadata entry.
pub fn delete_saved_photo(
    root_dir: &Path,
    file_path: &Path,
    move_to_recycle_bin: bool,
) -> Result<(), String> {
    if !file_path.exists() {
        // Still clean up stale metadata if present
        let mut index = load_library_index(root_dir);
        let key = metadata_key_for_path(root_dir, file_path);
        if index.items.remove(&key).is_some() {
            let _ = save_library_index(root_dir, &index);
        }
        return Ok(());
    }

    if !file_path.is_file() {
        return Err("Refusing to delete a non-file path.".to_string());
    }

    if move_to_recycle_bin {
        move_file_to_recycle_bin(file_path)?;
    } else {
        fs::remove_file(file_path)
            .map_err(|e| format!("Failed to delete {}: {}", file_path.display(), e))?;
    }

    let mut index = load_library_index(root_dir);
    let key = metadata_key_for_path(root_dir, file_path);
    if index.items.remove(&key).is_some() {
        let _ = save_library_index(root_dir, &index);
    }
    if let Some(db) = crate::db::shared_db() {
        let _ = db.delete_photo(&file_path.to_string_lossy());
    }
    let cache = shared_cache();
    cache.invalidate_photo_path(&file_path.to_string_lossy());
    cache.invalidate_dir(root_dir);
    Ok(())
}

#[cfg(windows)]
fn move_file_to_recycle_bin(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SHFILEOPSTRUCTW, SHFileOperationW,
    };

    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .chain(std::iter::once(0))
        .collect();

    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };

    let res = unsafe { SHFileOperationW(&mut op) };
    if res != 0 {
        return Err(format!(
            "Could not move {} to Recycle Bin (Windows error code {}).",
            path.display(),
            res
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_file_to_recycle_bin(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|e| format!("Failed to delete {}: {}", path.display(), e))
}

/// Result of pre-flight storage availability and low-disk-space checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskSpaceStatus {
    pub free_bytes: Option<u64>,
    pub low_space_warning: Option<String>,
}

/// Format a byte count as a concise human-readable MB/GB label for warnings.
pub fn format_bytes_human(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / GB)
    } else {
        format!("{:.0} MB", bytes as f64 / MB)
    }
}

/// Query free bytes available to the current user on the volume containing `path`.
#[cfg(windows)]
pub fn free_disk_space_bytes(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    // Walk up to the nearest existing ancestor so new subdirectories still resolve to their volume.
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }

    let wide: Vec<u16> = probe
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;

    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_available,
            &mut total_bytes,
            &mut total_free,
        )
    };
    if ok != 0 {
        Some(free_available)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn free_disk_space_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Pure helper that evaluates free space against required bytes and the 500 MB warning threshold.
pub fn evaluate_disk_space_guard(
    dir: &Path,
    free_bytes: Option<u64>,
    required_bytes: u64,
) -> Result<DiskSpaceStatus, String> {
    if let Some(free) = free_bytes {
        if required_bytes > 0 && free < required_bytes {
            return Err(format!(
                "Not enough free disk space in {} ({} available, {} required). Free up disk space or choose another folder.",
                dir.display(),
                format_bytes_human(free),
                format_bytes_human(required_bytes)
            ));
        }
        let remaining_after = free.saturating_sub(required_bytes);
        let low_space_warning = if remaining_after < LOW_DISK_SPACE_THRESHOLD_BYTES {
            Some(format!(
                "Low disk space on {}: only {} remaining. Free up space or switch capture folder to avoid interrupted shoots.",
                dir.display(),
                format_bytes_human(remaining_after)
            ))
        } else {
            None
        };
        Ok(DiskSpaceStatus {
            free_bytes: Some(free),
            low_space_warning,
        })
    } else {
        Ok(DiskSpaceStatus {
            free_bytes: None,
            low_space_warning: None,
        })
    }
}

/// Verify that `dir` resides on an accessible volume, is writable (not read-only or disconnected),
/// and has sufficient free space for `required_bytes`.
pub fn check_storage_ready(dir: &Path, required_bytes: u64) -> Result<DiskSpaceStatus, String> {
    // Detect disconnected external drives before attempting directory creation.
    let mut has_existing_ancestor = false;
    let mut probe = Some(dir);
    while let Some(p) = probe {
        if p.exists() {
            has_existing_ancestor = true;
            break;
        }
        probe = p.parent();
    }
    if !has_existing_ancestor {
        return Err(format!(
            "Target drive or folder is unavailable or disconnected: {}",
            dir.display()
        ));
    }

    fs::create_dir_all(dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!(
                "Folder is read-only or access is denied: {} ({})",
                dir.display(),
                e
            )
        } else {
            format!(
                "Could not access destination folder {}: {}",
                dir.display(),
                e
            )
        }
    })?;

    if let Ok(meta) = fs::metadata(dir) {
        if meta.permissions().readonly() {
            return Err(format!(
                "Destination folder is marked read-only: {}",
                dir.display()
            ));
        }
    }

    let free_bytes = free_disk_space_bytes(dir);
    evaluate_disk_space_guard(dir, free_bytes, required_bytes)
}

/// Summary returned after moving selected photos into a session subfolder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePhotosResult {
    pub folder_name: String,
    pub destination_dir: String,
    pub moved_count: usize,
    pub skipped_count: usize,
}

fn sanitize_folder_segment(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let final_name = cleaned.trim().trim_matches('.').to_string();
    if final_name.is_empty() || final_name.eq_ignore_ascii_case("Exports") {
        None
    } else {
        Some(final_name)
    }
}

/// Move selected photos into a session subfolder under `root_dir` without overwriting
/// existing filenames, migrating each photo's `library.json` metadata entry.
pub fn move_photos_to_folder(
    root_dir: &Path,
    file_paths: &[String],
    folder_name: &str,
) -> Result<MovePhotosResult, String> {
    if file_paths.is_empty() {
        return Err("No photographs were selected to move.".to_string());
    }
    let clean_folder = sanitize_folder_segment(folder_name).ok_or_else(|| {
        "Please enter a valid session folder name (cannot be empty or 'Exports').".to_string()
    })?;

    let target_dir = root_dir.join(&clean_folder);
    validate_capture_destination(&target_dir)?;

    let mut index = load_library_index(root_dir);
    let mut index_dirty = false;
    let mut moved_count = 0usize;
    let mut skipped_count = 0usize;

    for raw_path in file_paths {
        let src = PathBuf::from(raw_path);
        if !src.is_file() {
            skipped_count += 1;
            continue;
        }
        // Skip if already in the target folder
        if src.parent().is_some_and(|p| p == target_dir) {
            skipped_count += 1;
            continue;
        }
        let Some(filename) = src.file_name().and_then(|n| n.to_str()) else {
            skipped_count += 1;
            continue;
        };
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("PHOTO");
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("JPG");

        let mut dest = target_dir.join(filename);
        let mut counter = 1u32;
        while dest.exists() {
            dest = target_dir.join(format!("{}_{}.{}", stem, counter, ext));
            counter += 1;
        }

        // Atomic rename on same volume; safe copy + remove fallback if cross-volume.
        if fs::rename(&src, &dest).is_err() {
            fs::copy(&src, &dest).map_err(|e| {
                format!(
                    "Failed to copy {} to {}: {}",
                    src.display(),
                    dest.display(),
                    e
                )
            })?;
            fs::remove_file(&src).map_err(|e| {
                let _ = fs::remove_file(&dest);
                format!("Failed to remove original {} after copy: {}", src.display(), e)
            })?;
        }

        // Migrate culling metadata key in library.json and SQLite catalog
        let old_key = metadata_key_for_path(root_dir, &src);
        let new_key = metadata_key_for_path(root_dir, &dest);
        if let Some(mut meta) = index.items.remove(&old_key) {
            meta.folder = Some(clean_folder.clone());
            index.items.insert(new_key.clone(), meta);
            index_dirty = true;
        }
        if let Some(db) = crate::db::shared_db() {
            let _ = db.move_photo_record(
                &src.to_string_lossy(),
                &dest.to_string_lossy(),
                &new_key,
                &clean_folder,
            );
        }
        shared_cache().invalidate_photo_path(&src.to_string_lossy());

        moved_count += 1;
    }

    if moved_count > 0 {
        shared_cache().invalidate_dir(root_dir);
    }

    if index_dirty {
        let _ = save_library_index(root_dir, &index);
    }

    Ok(MovePhotosResult {
        folder_name: clean_folder,
        destination_dir: target_dir.to_string_lossy().to_string(),
        moved_count,
        skipped_count,
    })
}

/// Summary returned after copying picked / high-rated photos to a delivery folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPhotosResult {
    pub destination_dir: String,
    pub exported_count: usize,
    pub skipped_count: usize,
    pub exported_paths: Vec<String>,
    #[serde(default)]
    pub storage_warning: Option<String>,
}

/// Copy selected photos to a delivery folder without overwriting existing files.
pub fn export_selected_photos(
    root_dir: &Path,
    file_paths: &[String],
    destination_dir: Option<&Path>,
) -> Result<ExportPhotosResult, String> {
    if file_paths.is_empty() {
        return Err("No photographs were selected for export.".to_string());
    }

    let target_dir = match destination_dir {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => {
            let today = format_modified_fallback(now_epoch_ms());
            let date_part = today.split(' ').next().unwrap_or("export");
            root_dir
                .join("Exports")
                .join(format!("Picked_{}", date_part))
        }
    };

    let required_bytes: u64 = file_paths
        .iter()
        .filter_map(|p| fs::metadata(p).ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum();
    let space_status = check_storage_ready(&target_dir, required_bytes)?;

    let mut exported_paths = Vec::new();
    let mut skipped_count = 0usize;

    for raw_path in file_paths {
        let src = PathBuf::from(raw_path);
        if !src.is_file() {
            skipped_count += 1;
            continue;
        }
        let Some(filename) = src.file_name().and_then(|n| n.to_str()) else {
            skipped_count += 1;
            continue;
        };
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("PHOTO");
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("JPG");

        let mut dest = target_dir.join(filename);
        let mut counter = 1u32;
        while dest.exists() {
            dest = target_dir.join(format!("{}_{}.{}", stem, counter, ext));
            counter += 1;
        }

        fs::copy(&src, &dest).map_err(|e| {
            format!(
                "Failed to copy {} to {}: {}",
                src.display(),
                dest.display(),
                e
            )
        })?;
        exported_paths.push(dest.to_string_lossy().to_string());
    }

    Ok(ExportPhotosResult {
        destination_dir: target_dir.to_string_lossy().to_string(),
        exported_count: exported_paths.len(),
        skipped_count,
        exported_paths,
        storage_warning: space_status.low_space_warning,
    })
}

/// Event emitted when the active capture directory changes on disk (Explorer rename/add/delete).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaLibraryChangedEvent {
    pub capture_dir: String,
    pub timestamp_ms: u64,
}

/// Compute a lightweight fingerprint over supported photos in `root_dir` and immediate
/// session subfolders (ignoring `.tetherdesk-cache`, `library.json`, `Exports`, and temp files).
pub fn compute_library_fingerprint(root_dir: &Path) -> u64 {
    if !root_dir.exists() {
        return 0;
    }

    let mut items: Vec<(String, u64, u64)> = Vec::new();
    let Ok(read_dir) = fs::read_dir(root_dir) else {
        return 0;
    };

    for entry in read_dir.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if meta.is_file() {
            if is_supported_photo_filename(&path).is_some() {
                let modified_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let rel = metadata_key_for_path(root_dir, &path);
                items.push((rel, meta.len(), modified_ms));
            }
        } else if meta.is_dir() {
            let folder_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if folder_name.starts_with('.') || folder_name.eq_ignore_ascii_case("Exports") {
                continue;
            }
            if let Ok(sub_dir) = fs::read_dir(&path) {
                for sub_entry in sub_dir.flatten() {
                    let Ok(sub_meta) = sub_entry.metadata() else {
                        continue;
                    };
                    if !sub_meta.is_file() {
                        continue;
                    }
                    let sub_path = sub_entry.path();
                    if is_supported_photo_filename(&sub_path).is_some() {
                        let modified_ms = sub_meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        let rel = metadata_key_for_path(root_dir, &sub_path);
                        items.push((rel, sub_meta.len(), modified_ms));
                    }
                }
            }
        }
    }

    items.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    items.len().hash(&mut hasher);
    for item in items {
        item.hash(&mut hasher);
    }
    hasher.finish()
}

/// Spawn a lightweight background watcher on the active capture directory that automatically
/// notifies the UI whenever photos are added, renamed, or deleted externally (e.g. Windows Explorer).
pub fn spawn_capture_folder_watcher<F>(
    capture_settings: SharedCaptureSettings,
    stop_flag: Arc<AtomicBool>,
    on_change: F,
) where
    F: Fn(MediaLibraryChangedEvent) + Send + 'static,
{
    let _ = thread::Builder::new()
        .name("tetherdesk-folder-watcher".to_string())
        .spawn(move || {
            run_capture_folder_watcher(capture_settings, stop_flag, on_change);
        });
}

#[cfg(windows)]
fn run_capture_folder_watcher<F>(
    capture_settings: SharedCaptureSettings,
    stop_flag: Arc<AtomicBool>,
    on_change: F,
) where
    F: Fn(MediaLibraryChangedEvent) + Send + 'static,
{
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FindFirstChangeNotificationW(
            lpPathName: *const u16,
            bWatchSubtree: i32,
            dwNotifyFilter: u32,
        ) -> isize;
        fn FindNextChangeNotification(hChangeHandle: isize) -> i32;
        fn FindCloseChangeNotification(hChangeHandle: isize) -> i32;
        fn WaitForSingleObject(hHandle: isize, dwMilliseconds: u32) -> u32;
    }

    const INVALID_HANDLE_VALUE: isize = -1;
    const WAIT_OBJECT_0: u32 = 0;
    const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x0000_0001;
    const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x0000_0002;
    const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x0000_0008;
    const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x0000_0010;
    const WATCH_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    struct ChangeHandleGuard(isize);
    impl Drop for ChangeHandleGuard {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    FindCloseChangeNotification(self.0);
                }
            }
        }
    }

    let mut active_dir: Option<PathBuf> = None;
    let mut handle_guard: Option<ChangeHandleGuard> = None;
    let mut last_fingerprint: u64 = 0;

    while !stop_flag.load(Ordering::Relaxed) {
        let configured_dir = capture_settings
            .read()
            .map(|g| PathBuf::from(&g.capture_dir))
            .unwrap_or_else(|_| default_capture_dir());

        if active_dir.as_ref() != Some(&configured_dir) {
            handle_guard = None;
            active_dir = Some(configured_dir.clone());
            last_fingerprint = compute_library_fingerprint(&configured_dir);
        }

        if handle_guard.is_none() {
            if configured_dir.is_dir() {
                let wide: Vec<u16> = configured_dir
                    .as_os_str()
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let raw = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 1, WATCH_FILTER) };
                if raw != 0 && raw != INVALID_HANDLE_VALUE {
                    handle_guard = Some(ChangeHandleGuard(raw));
                }
            }
            if handle_guard.is_none() {
                thread::sleep(Duration::from_millis(800));
                continue;
            }
        }

        if let Some(ref guard) = handle_guard {
            let wait_res = unsafe { WaitForSingleObject(guard.0, 500) };
            if wait_res == WAIT_OBJECT_0 {
                // Debounce bursts of Explorer file operations (multi-file copy/delete/rename).
                thread::sleep(Duration::from_millis(350));
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }

                // Re-arm notification handle before computing fingerprint so we don't miss changes.
                let rearmed = unsafe { FindNextChangeNotification(guard.0) };
                if rearmed == 0 {
                    handle_guard = None;
                }

                let next_fingerprint = compute_library_fingerprint(&configured_dir);
                if next_fingerprint != last_fingerprint {
                    last_fingerprint = next_fingerprint;
                    shared_cache().invalidate_dir(&configured_dir);
                    on_change(MediaLibraryChangedEvent {
                        capture_dir: configured_dir.to_string_lossy().to_string(),
                        timestamp_ms: now_epoch_ms(),
                    });
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn run_capture_folder_watcher<F>(
    capture_settings: SharedCaptureSettings,
    stop_flag: Arc<AtomicBool>,
    on_change: F,
) where
    F: Fn(MediaLibraryChangedEvent) + Send + 'static,
{
    let mut active_dir: Option<PathBuf> = None;
    let mut last_fingerprint: u64 = 0;

    while !stop_flag.load(Ordering::Relaxed) {
        let configured_dir = capture_settings
            .read()
            .map(|g| PathBuf::from(&g.capture_dir))
            .unwrap_or_else(|_| default_capture_dir());

        if active_dir.as_ref() != Some(&configured_dir) {
            active_dir = Some(configured_dir.clone());
            last_fingerprint = compute_library_fingerprint(&configured_dir);
        } else {
            let next_fingerprint = compute_library_fingerprint(&configured_dir);
            if next_fingerprint != last_fingerprint {
                last_fingerprint = next_fingerprint;
                on_change(MediaLibraryChangedEvent {
                    capture_dir: configured_dir.to_string_lossy().to_string(),
                    timestamp_ms: now_epoch_ms(),
                });
            }
        }
        thread::sleep(Duration::from_millis(1500));
    }
}

/// Open a native Windows Explorer folder picker dialog (`IFileOpenDialog` with `FOS_PICKFOLDERS`).
/// Returns `Ok(None)` if the user cancels the dialog.
#[cfg(windows)]
pub fn pick_folder_dialog(
    title: Option<&str>,
    initial_dir: Option<&Path>,
) -> Result<Option<String>, String> {
    use std::ffi::c_void;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::PCWSTR;

    const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;

    let title_owned = title.map(ToString::to_string);
    let initial_owned = initial_dir.map(|p| p.to_path_buf());

    // Run IFileOpenDialog on a dedicated STA thread so COM apartment mode is always valid.
    std::thread::spawn(move || -> Result<Option<String>, String> {
        struct ComStaGuard(bool);
        impl Drop for ComStaGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }

        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let _guard = ComStaGuard(hr.is_ok());

        let dialog: IFileOpenDialog = unsafe {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("Could not create Windows folder dialog: {}", e))?
        };

        unsafe {
            let options = dialog
                .GetOptions()
                .map_err(|e| format!("GetOptions failed: {}", e))?;
            dialog
                .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(|e| format!("SetOptions failed: {}", e))?;

            if let Some(ref t) = title_owned {
                let wide_title: Vec<u16> = t.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = dialog.SetTitle(PCWSTR(wide_title.as_ptr()));
            }

            if let Some(ref dir) = initial_owned {
                if dir.exists() {
                    let wide_dir: Vec<u16> = dir
                        .to_string_lossy()
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    if let Ok(item) =
                        SHCreateItemFromParsingName::<PCWSTR, _, IShellItem>(PCWSTR(wide_dir.as_ptr()), None)
                    {
                        let _ = dialog.SetFolder(&item);
                    }
                }
            }

            match dialog.Show(None) {
                Ok(()) => {
                    let result_item = dialog
                        .GetResult()
                        .map_err(|e| format!("GetResult failed: {}", e))?;
                    let raw_path = result_item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| format!("GetDisplayName failed: {}", e))?;
                    let path_str = raw_path
                        .to_string()
                        .map_err(|e| format!("Invalid UTF-16 folder path: {}", e))?;
                    CoTaskMemFree(Some(raw_path.0 as *const c_void));
                    Ok(Some(path_str))
                }
                Err(err) if err.code().0 == HRESULT_ERROR_CANCELLED => Ok(None),
                Err(err) => Err(format!("Folder dialog error: {}", err)),
            }
        }
    })
    .join()
    .map_err(|_| "Folder picker thread terminated unexpectedly.".to_string())?
}

#[cfg(not(windows))]
pub fn pick_folder_dialog(
    _title: Option<&str>,
    _initial_dir: Option<&Path>,
) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_metadata_roundtrip_and_delete() {
        let temp_root = std::env::temp_dir().join(format!(
            "tetherdesk-media-test-{}",
            now_epoch_ms()
        ));
        fs::create_dir_all(&temp_root).unwrap();

        // Create a minimal valid JPEG file
        let jpg_path = temp_root.join("DSC_0001.JPG");
        fs::write(&jpg_path, [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9]).unwrap();

        save_media_metadata(
            &temp_root,
            &jpg_path,
            5,
            true,
            false,
            Some("Portraits".to_string()),
        )
        .unwrap();

        let listed = list_saved_photos(&temp_root).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "DSC_0001.JPG");
        assert_eq!(listed[0].rating, 5);
        assert!(listed[0].flagged);
        assert_eq!(listed[0].folder, "Portraits");
        assert_eq!(
            listed[0].preview_path.as_deref(),
            Some(jpg_path.to_string_lossy().as_ref())
        );
        assert!(listed[0].preview_data_url.is_none());

        delete_saved_photo(&temp_root, &jpg_path, false).unwrap();
        assert!(!jpg_path.exists());
        let listed_after = list_saved_photos(&temp_root).unwrap();
        assert!(listed_after.is_empty());

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn paginated_library_scans_beyond_500_without_truncation() {
        let temp_root = std::env::temp_dir().join(format!(
            "tetherdesk-media-page-test-{}",
            now_epoch_ms()
        ));
        fs::create_dir_all(&temp_root).unwrap();

        let total_files = 525usize;
        let minimal_jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9];
        for i in 0..total_files {
            let p = temp_root.join(format!("DSC_{:04}.JPG", i));
            fs::write(&p, minimal_jpg).unwrap();
        }

        let page1 = list_saved_photos_page(&temp_root, 0, 200).unwrap();
        assert_eq!(page1.total_count, total_files);
        assert_eq!(page1.offset, 0);
        assert_eq!(page1.limit, 200);
        assert_eq!(page1.items.len(), 200);
        assert!(page1.has_more);

        let page2 = list_saved_photos_page(&temp_root, 200, 200).unwrap();
        assert_eq!(page2.total_count, total_files);
        assert_eq!(page2.offset, 200);
        assert_eq!(page2.items.len(), 200);
        assert!(page2.has_more);

        let page3 = list_saved_photos_page(&temp_root, 400, 200).unwrap();
        assert_eq!(page3.total_count, total_files);
        assert_eq!(page3.offset, 400);
        assert_eq!(page3.items.len(), 125);
        assert!(!page3.has_more);

        // Offset beyond end returns empty page cleanly
        let page4 = list_saved_photos_page(&temp_root, 999, 200).unwrap();
        assert_eq!(page4.total_count, total_files);
        assert!(page4.items.is_empty());
        assert!(!page4.has_more);

        // Ensure no duplicates across pages
        let mut seen = std::collections::HashSet::new();
        for item in page1
            .items
            .iter()
            .chain(page2.items.iter())
            .chain(page3.items.iter())
        {
            assert!(seen.insert(item.id.clone()), "duplicate photo {}", item.id);
        }
        assert_eq!(seen.len(), total_files);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn disk_space_guard_warns_below_500mb_and_blocks_insufficient_space() {
        let dir = Path::new("C:\\Captures");

        // Plenty of free space -> no warning
        let ok = evaluate_disk_space_guard(dir, Some(2 * 1024 * 1024 * 1024), 25 * 1024 * 1024)
            .unwrap();
        assert!(ok.low_space_warning.is_none());

        // Below 500 MB after write -> warning emitted
        let low = evaluate_disk_space_guard(dir, Some(400 * 1024 * 1024), 20 * 1024 * 1024)
            .unwrap();
        assert!(low.low_space_warning.is_some());

        // Less free space than required -> error blocks write
        let err = evaluate_disk_space_guard(dir, Some(10 * 1024 * 1024), 25 * 1024 * 1024);
        assert!(err.is_err());
    }

    #[test]
    fn library_fingerprint_tracks_photo_changes_and_ignores_cache() {
        let temp_root = std::env::temp_dir().join(format!(
            "tetherdesk-fp-test-{}",
            now_epoch_ms()
        ));
        fs::create_dir_all(&temp_root).unwrap();

        let fp_empty = compute_library_fingerprint(&temp_root);

        // Writing cache / sidecar files must not change the photo fingerprint
        fs::create_dir_all(temp_root.join(PREVIEW_CACHE_DIRNAME)).unwrap();
        fs::write(temp_root.join(PREVIEW_CACHE_DIRNAME).join("abc.jpg"), [1, 2, 3]).unwrap();
        fs::write(temp_root.join(LIBRARY_INDEX_FILENAME), "{}").unwrap();
        assert_eq!(compute_library_fingerprint(&temp_root), fp_empty);

        // Adding a photo changes the fingerprint
        let jpg_path = temp_root.join("DSC_0001.JPG");
        fs::write(&jpg_path, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        let fp_added = compute_library_fingerprint(&temp_root);
        assert_ne!(fp_added, fp_empty);

        // Renaming the photo changes the fingerprint
        let renamed_path = temp_root.join("DSC_0001_renamed.JPG");
        fs::rename(&jpg_path, &renamed_path).unwrap();
        let fp_renamed = compute_library_fingerprint(&temp_root);
        assert_ne!(fp_renamed, fp_added);

        // Deleting returns to empty fingerprint
        fs::remove_file(&renamed_path).unwrap();
        assert_eq!(compute_library_fingerprint(&temp_root), fp_empty);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn capture_settings_persistence_across_restart_and_never_moves_existing_photos() {
        let base = std::env::temp_dir().join(format!(
            "tetherdesk-settings-test-{}",
            now_epoch_ms()
        ));
        let folder_a = base.join("ShootA");
        let folder_b = base.join("ShootB");
        let settings_file = base.join("settings.json");
        fs::create_dir_all(&folder_a).unwrap();

        let existing_photo = folder_a.join("DSC_0001.JPG");
        fs::write(&existing_photo, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();

        // Save initial destination and simulate app restart reload
        let saved_a = save_capture_settings_to_path(
            &settings_file,
            &CaptureSettings {
                capture_dir: folder_a.to_string_lossy().to_string(),
                transfer_mode: TransferMode::All,
                session_name: Some("Portraits".to_string()),
            },
        )
        .unwrap();
        let reloaded_a = load_capture_settings_from_path(&settings_file);
        assert_eq!(reloaded_a, saved_a);
        assert_eq!(reloaded_a.effective_capture_dir(), folder_a.join("Portraits"));

        // Change destination to folder_b (auto-created & validated)
        let saved_b = save_capture_settings_to_path(
            &settings_file,
            &CaptureSettings {
                capture_dir: folder_b.to_string_lossy().to_string(),
                transfer_mode: TransferMode::JpegFirst,
                session_name: None,
            },
        )
        .unwrap();
        let reloaded_b = load_capture_settings_from_path(&settings_file);
        assert_eq!(reloaded_b, saved_b);
        assert!(folder_b.is_dir());

        // Previously captured photo must remain untouched in folder_a (never moved)
        assert!(existing_photo.exists());
        assert!(!folder_b.join("DSC_0001.JPG").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn capture_settings_rejects_disconnected_drive_and_preserves_previous_valid_path() {
        let base = std::env::temp_dir().join(format!(
            "tetherdesk-invalid-path-test-{}",
            now_epoch_ms()
        ));
        let valid_dir = base.join("Valid");
        let settings_file = base.join("settings.json");
        fs::create_dir_all(&valid_dir).unwrap();

        let initial = save_capture_settings_to_path(
            &settings_file,
            &CaptureSettings {
                capture_dir: valid_dir.to_string_lossy().to_string(),
                transfer_mode: TransferMode::All,
                session_name: None,
            },
        )
        .unwrap();

        // Attempt to save a path on a non-existent / disconnected drive or impossible root
        let invalid_target = if cfg!(windows) {
            r"Q:\__tetherdesk_nonexistent_drive__\Captures".to_string()
        } else {
            "/__tetherdesk_nonexistent_root__/Captures".to_string()
        };
        let res = save_capture_settings_to_path(
            &settings_file,
            &CaptureSettings {
                capture_dir: invalid_target,
                transfer_mode: TransferMode::All,
                session_name: None,
            },
        );
        assert!(res.is_err());

        // Previous valid persisted path must remain intact (never silently substituted)
        let still_valid = load_capture_settings_from_path(&settings_file);
        assert_eq!(still_valid, initial);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn move_photos_to_folder_moves_files_and_preserves_metadata() {
        let root = std::env::temp_dir().join(format!(
            "tetherdesk-move-test-{}",
            now_epoch_ms()
        ));
        fs::create_dir_all(&root).unwrap();

        let photo1 = root.join("DSC_0001.JPG");
        let photo2 = root.join("DSC_0002.JPG");
        fs::write(&photo1, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
        fs::write(&photo2, [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();

        save_media_metadata(&root, &photo1, 4, true, false, None).unwrap();

        let res = move_photos_to_folder(
            &root,
            &[
                photo1.to_string_lossy().to_string(),
                photo2.to_string_lossy().to_string(),
            ],
            "Selects",
        )
        .unwrap();

        assert_eq!(res.folder_name, "Selects");
        assert_eq!(res.moved_count, 2);
        assert_eq!(res.skipped_count, 0);
        assert!(!photo1.exists());
        assert!(root.join("Selects").join("DSC_0001.JPG").exists());
        assert!(root.join("Selects").join("DSC_0002.JPG").exists());

        let listed = list_saved_photos(&root).unwrap();
        let moved1 = listed.iter().find(|p| p.filename == "DSC_0001.JPG").unwrap();
        assert_eq!(moved1.folder, "Selects");
        assert_eq!(moved1.rating, 4);
        assert!(moved1.flagged);

        let _ = fs::remove_dir_all(&root);
    }
}

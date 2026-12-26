//! High-performance in-memory L1 caching engine powered by `moka` (W-TinyLFU).
//!
//! Sits in front of SQLite (`db.rs`) and filesystem scans (`media.rs`) so
//! paginated library browsing, EXIF lookups, and preview path resolution stay
//! sub-millisecond on multi-thousand-shot libraries.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use moka::sync::Cache;
use serde::{Deserialize, Serialize};

use crate::media::SavedPhoto;

/// Lightweight directory scan entry cached per capture root so paginated
/// `list_saved_photos(offset, limit)` requests avoid re-walking NTFS on every page.
#[derive(Debug, Clone)]
pub struct ScannedPhotoEntry {
    pub path: PathBuf,
    pub default_folder: String,
    pub format: &'static str,
    pub file_size_bytes: u64,
    pub modified_ms: u64,
}

/// Runtime telemetry snapshot for the Moka caching engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub photo_entries: u64,
    pub dir_scan_entries: u64,
    pub preview_entries: u64,
    pub hits: u64,
    pub misses: u64,
    pub hit_rate_percent: u8,
}

/// Process-wide Moka L1 cache engine with bounded W-TinyLFU eviction and TTL/TTI policies.
pub struct MokaCacheEngine {
    /// Cached sorted photo entries per capture root directory (TTL: 15s, max 16 roots).
    dir_entries: Cache<PathBuf, Arc<Vec<ScannedPhotoEntry>>>,
    /// Cached `SavedPhoto` records keyed by `"{file_path}|{size}|{modified_ms}"` (max 10,000, TTI: 30m).
    photos: Cache<String, SavedPhoto>,
    /// Cached disk preview path keyed by `"{file_path}|{size}|{modified_ms}"` (max 10,000, TTI: 30m).
    preview_paths: Cache<String, String>,
    hits: AtomicU64,
    misses: AtomicU64,
}

static GLOBAL_CACHE: OnceLock<Arc<MokaCacheEngine>> = OnceLock::new();

/// Return the process-wide Moka caching engine singleton.
pub fn shared_cache() -> Arc<MokaCacheEngine> {
    Arc::clone(GLOBAL_CACHE.get_or_init(|| Arc::new(MokaCacheEngine::new())))
}

impl MokaCacheEngine {
    pub fn new() -> Self {
        let dir_entries = Cache::builder()
            .max_capacity(16)
            .time_to_live(Duration::from_secs(15))
            .build();

        let photos = Cache::builder()
            .max_capacity(10_000)
            .time_to_idle(Duration::from_secs(30 * 60))
            .build();

        let preview_paths = Cache::builder()
            .max_capacity(10_000)
            .time_to_idle(Duration::from_secs(30 * 60))
            .build();

        Self {
            dir_entries,
            photos,
            preview_paths,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    pub fn photo_cache_key(file_path: &str, file_size_bytes: u64, modified_ms: u64) -> String {
        format!("{}|{}|{}", file_path, file_size_bytes, modified_ms)
    }

    pub fn get_dir_entries(&self, root_dir: &Path) -> Option<Arc<Vec<ScannedPhotoEntry>>> {
        match self.dir_entries.get(root_dir) {
            Some(entries) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(entries)
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn put_dir_entries(&self, root_dir: PathBuf, entries: Arc<Vec<ScannedPhotoEntry>>) {
        self.dir_entries.insert(root_dir, entries);
    }

    pub fn invalidate_dir(&self, root_dir: &Path) {
        self.dir_entries.invalidate(root_dir);
    }

    pub fn get_photo(
        &self,
        file_path: &str,
        file_size_bytes: u64,
        modified_ms: u64,
    ) -> Option<SavedPhoto> {
        let key = Self::photo_cache_key(file_path, file_size_bytes, modified_ms);
        match self.photos.get(&key) {
            Some(photo) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(photo)
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn put_photo(&self, photo: &SavedPhoto) {
        let key = Self::photo_cache_key(&photo.file_path, photo.file_size_bytes, photo.modified_ms);
        if let Some(ref preview) = photo.preview_path {
            self.preview_paths.insert(key.clone(), preview.clone());
        }
        self.photos.insert(key, photo.clone());
    }

    /// Update culling metadata in-place for any cached entry matching `file_path`,
    /// or invalidate it if metadata cannot be patched cleanly.
    pub fn update_photo_culling(
        &self,
        file_path: &str,
        rating: u8,
        flagged: bool,
        rejected: bool,
        folder: Option<&str>,
    ) {
        let prefix = format!("{}|", file_path);
        let matching_keys: Vec<String> = self
            .photos
            .iter()
            .filter_map(|(k, _)| {
                if k.starts_with(&prefix) {
                    Some((*k).clone())
                } else {
                    None
                }
            })
            .collect();

        for key in matching_keys {
            if let Some(mut cached) = self.photos.get(&key) {
                cached.rating = rating.min(5);
                cached.flagged = flagged;
                cached.rejected = rejected;
                if let Some(f) = folder.filter(|s| !s.trim().is_empty()) {
                    cached.folder = f.trim().to_string();
                }
                self.photos.insert(key, cached);
            }
        }
    }

    pub fn invalidate_photo_path(&self, file_path: &str) {
        let prefix = format!("{}|", file_path);
        let keys: Vec<String> = self
            .photos
            .iter()
            .filter_map(|(k, _)| {
                if k.starts_with(&prefix) {
                    Some((*k).clone())
                } else {
                    None
                }
            })
            .collect();
        for key in keys {
            self.photos.invalidate(&key);
            self.preview_paths.invalidate(&key);
        }
    }

    pub fn get_preview_path(
        &self,
        file_path: &str,
        file_size_bytes: u64,
        modified_ms: u64,
    ) -> Option<String> {
        let key = Self::photo_cache_key(file_path, file_size_bytes, modified_ms);
        match self.preview_paths.get(&key) {
            Some(path) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(path)
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn put_preview_path(
        &self,
        file_path: &str,
        file_size_bytes: u64,
        modified_ms: u64,
        preview_path: String,
    ) {
        let key = Self::photo_cache_key(file_path, file_size_bytes, modified_ms);
        self.preview_paths.insert(key, preview_path);
    }

    pub fn clear_all(&self) {
        self.dir_entries.invalidate_all();
        self.photos.invalidate_all();
        self.preview_paths.invalidate_all();
        self.dir_entries.run_pending_tasks();
        self.photos.run_pending_tasks();
        self.preview_paths.run_pending_tasks();
        self.hits.store(0, Ordering::Relaxed);
        self.misses.store(0, Ordering::Relaxed);
    }

    pub fn stats(&self) -> CacheStats {
        self.dir_entries.run_pending_tasks();
        self.photos.run_pending_tasks();
        self.preview_paths.run_pending_tasks();

        let hits = self.hits.load(Ordering::Relaxed);
        let misses = self.misses.load(Ordering::Relaxed);
        let total = hits.saturating_add(misses);
        let hit_rate_percent = hits
            .saturating_mul(100)
            .checked_div(total)
            .map_or(0, |rate| rate.min(100) as u8);

        CacheStats {
            photo_entries: self.photos.entry_count(),
            dir_scan_entries: self.dir_entries.entry_count(),
            preview_entries: self.preview_paths.entry_count(),
            hits,
            misses,
            hit_rate_percent,
        }
    }
}

impl Default for MokaCacheEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moka_cache_engine_caches_photos_dirs_and_invalidates_cleanly() {
        let engine = MokaCacheEngine::new();
        let root = PathBuf::from(r"C:\Shoots");

        assert!(engine.get_dir_entries(&root).is_none());

        let entries = Arc::new(vec![ScannedPhotoEntry {
            path: root.join("DSC_0001.JPG"),
            default_folder: "Session Captures".to_string(),
            format: "JPEG",
            file_size_bytes: 1024,
            modified_ms: 5000,
        }]);
        engine.put_dir_entries(root.clone(), Arc::clone(&entries));
        let hit = engine.get_dir_entries(&root).expect("dir scan should hit");
        assert_eq!(hit.len(), 1);

        let photo = SavedPhoto {
            id: "disk:DSC_0001.JPG".to_string(),
            filename: "DSC_0001.JPG".to_string(),
            file_path: r"C:\Shoots\DSC_0001.JPG".to_string(),
            folder: "Session Captures".to_string(),
            format: "JPEG".to_string(),
            file_size_bytes: 1024,
            preview_path: Some(r"C:\Shoots\DSC_0001.JPG".to_string()),
            preview_data_url: None,
            width: Some(4288),
            height: Some(2848),
            captured_at: None,
            camera_model: Some("D5000".to_string()),
            shutter_speed: None,
            aperture: None,
            iso: None,
            focal_length: None,
            lens_model: None,
            orientation: Some(1),
            rating: 0,
            flagged: false,
            rejected: false,
            modified_ms: 5000,
        };
        engine.put_photo(&photo);

        let cached = engine
            .get_photo(r"C:\Shoots\DSC_0001.JPG", 1024, 5000)
            .expect("photo should hit L1 moka cache");
        assert_eq!(cached.rating, 0);

        engine.update_photo_culling(r"C:\Shoots\DSC_0001.JPG", 5, true, false, Some("Selects"));
        let updated = engine
            .get_photo(r"C:\Shoots\DSC_0001.JPG", 1024, 5000)
            .unwrap();
        assert_eq!(updated.rating, 5);
        assert!(updated.flagged);
        assert_eq!(updated.folder, "Selects");

        let stats = engine.stats();
        assert!(stats.hits >= 3);
        assert!(stats.photo_entries >= 1);

        engine.invalidate_photo_path(r"C:\Shoots\DSC_0001.JPG");
        assert!(engine.get_photo(r"C:\Shoots\DSC_0001.JPG", 1024, 5000).is_none());

        engine.clear_all();
        assert_eq!(engine.stats().photo_entries, 0);
        assert_eq!(engine.stats().dir_scan_entries, 0);
    }
}

//! Embedded SQLite database (`tetherdesk.db`) for durable settings persistence,
//! cached photo catalog / EXIF indexing, culling metadata, and shoot session notes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::camera::types::{LogLevel, LogRecord, now_epoch_ms};
use crate::media::SavedPhoto;

/// Persisted Home / session activity entry stored in SQLite (`activity_events`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedActivityEvent {
    pub id: String,
    pub timestamp: String,
    pub kind: String,
    pub level: String,
    pub title: String,
    pub detail: String,
}

/// Persisted notification entry stored in SQLite (`notifications`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedNotificationItem {
    pub id: String,
    pub timestamp: String,
    pub level: String,
    pub title: String,
    pub message: String,
    pub read: bool,
}

const DB_FILENAME: &str = "tetherdesk.db";

static GLOBAL_DB: OnceLock<Option<Arc<AppDatabase>>> = OnceLock::new();

pub fn database_file_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("TetherDesk").join(DB_FILENAME);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join(".tetherdesk")
            .join(DB_FILENAME);
    }
    std::env::temp_dir().join("TetherDesk").join(DB_FILENAME)
}

/// Thread-safe handle to the embedded SQLite database.
pub struct AppDatabase {
    conn: Mutex<Connection>,
}

/// Return the process-wide SQLite database instance (initializing schema on first access).
pub fn shared_db() -> Option<Arc<AppDatabase>> {
    GLOBAL_DB
        .get_or_init(|| AppDatabase::open_default().ok().map(Arc::new))
        .clone()
}

impl AppDatabase {
    pub fn open_default() -> Result<Self, String> {
        Self::open_at(&database_file_path())
    }

    pub fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create database directory: {}", e))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("Failed to open SQLite database {}: {}", path.display(), e))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 3000;",
        )
        .map_err(|e| format!("Failed to configure SQLite pragmas: {}", e))?;

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS photo_catalog (
                file_path TEXT PRIMARY KEY,
                root_dir TEXT NOT NULL,
                rel_key TEXT NOT NULL,
                filename TEXT NOT NULL,
                folder TEXT NOT NULL,
                format TEXT NOT NULL,
                file_size_bytes INTEGER NOT NULL,
                modified_ms INTEGER NOT NULL,
                preview_path TEXT,
                width INTEGER,
                height INTEGER,
                captured_at TEXT,
                camera_model TEXT,
                shutter_speed TEXT,
                aperture TEXT,
                iso TEXT,
                focal_length TEXT,
                lens_model TEXT,
                orientation INTEGER,
                rating INTEGER NOT NULL DEFAULT 0,
                flagged INTEGER NOT NULL DEFAULT 0,
                rejected INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_photo_catalog_root_mod
                ON photo_catalog (root_dir, modified_ms DESC);

            CREATE INDEX IF NOT EXISTS idx_photo_catalog_root_rel
                ON photo_catalog (root_dir, rel_key);

            CREATE TABLE IF NOT EXISTS session_notes (
                session_key TEXT PRIMARY KEY,
                notes TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS activity_events (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                kind TEXT NOT NULL,
                level TEXT NOT NULL,
                title TEXT NOT NULL,
                detail TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_activity_events_created
                ON activity_events (created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS notifications (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                level TEXT NOT NULL,
                title TEXT NOT NULL,
                message TEXT NOT NULL,
                read INTEGER NOT NULL DEFAULT 0,
                created_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notifications_created
                ON notifications (created_at_ms DESC);

            CREATE TABLE IF NOT EXISTS diagnostic_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp_ms INTEGER NOT NULL,
                level TEXT NOT NULL,
                category TEXT NOT NULL,
                message TEXT NOT NULL,
                technical_detail TEXT
            );",
        )
        .map_err(|e| format!("Failed to initialize SQLite schema: {}", e))?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at_ms = excluded.updated_at_ms",
            params![key, value, now_epoch_ms() as i64],
        )
        .map_err(|e| format!("Failed to save setting '{}': {}", key, e))?;
        Ok(())
    }

    /// Look up a cached photo row if its `file_size_bytes` and `modified_ms` still match disk.
    pub fn get_cached_photo(
        &self,
        file_path: &str,
        file_size_bytes: u64,
        modified_ms: u64,
    ) -> Option<SavedPhoto> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT rel_key, filename, file_path, folder, format, file_size_bytes,
                    preview_path, width, height, captured_at, camera_model,
                    shutter_speed, aperture, iso, focal_length, lens_model,
                    orientation, rating, flagged, rejected, modified_ms
             FROM photo_catalog
             WHERE file_path = ?1 AND file_size_bytes = ?2 AND modified_ms = ?3",
            params![file_path, file_size_bytes as i64, modified_ms as i64],
            |row| {
                let rel_key: String = row.get(0)?;
                let rating: i64 = row.get(17)?;
                let flagged: i64 = row.get(18)?;
                let rejected: i64 = row.get(19)?;
                let mod_ms: i64 = row.get(20)?;
                Ok(SavedPhoto {
                    id: format!("disk:{}", rel_key),
                    filename: row.get(1)?,
                    file_path: row.get(2)?,
                    folder: row.get(3)?,
                    format: row.get(4)?,
                    file_size_bytes: row.get::<_, i64>(5)? as u64,
                    preview_path: row.get(6)?,
                    preview_data_url: None,
                    width: row.get::<_, Option<i64>>(7)?.map(|v| v as u32),
                    height: row.get::<_, Option<i64>>(8)?.map(|v| v as u32),
                    captured_at: row.get(9)?,
                    camera_model: row.get(10)?,
                    shutter_speed: row.get(11)?,
                    aperture: row.get(12)?,
                    iso: row.get(13)?,
                    focal_length: row.get(14)?,
                    lens_model: row.get(15)?,
                    orientation: row.get::<_, Option<i64>>(16)?.map(|v| v as u16),
                    rating: rating.clamp(0, 5) as u8,
                    flagged: flagged != 0,
                    rejected: rejected != 0,
                    modified_ms: mod_ms.max(0) as u64,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Insert or refresh a photo catalog row in SQLite.
    pub fn upsert_photo(
        &self,
        root_dir: &str,
        rel_key: &str,
        photo: &SavedPhoto,
    ) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO photo_catalog (
                file_path, root_dir, rel_key, filename, folder, format,
                file_size_bytes, modified_ms, preview_path, width, height,
                captured_at, camera_model, shutter_speed, aperture, iso,
                focal_length, lens_model, orientation, rating, flagged,
                rejected, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21,
                ?22, ?23
             )
             ON CONFLICT(file_path) DO UPDATE SET
                root_dir = excluded.root_dir,
                rel_key = excluded.rel_key,
                filename = excluded.filename,
                folder = excluded.folder,
                format = excluded.format,
                file_size_bytes = excluded.file_size_bytes,
                modified_ms = excluded.modified_ms,
                preview_path = excluded.preview_path,
                width = excluded.width,
                height = excluded.height,
                captured_at = excluded.captured_at,
                camera_model = excluded.camera_model,
                shutter_speed = excluded.shutter_speed,
                aperture = excluded.aperture,
                iso = excluded.iso,
                focal_length = excluded.focal_length,
                lens_model = excluded.lens_model,
                orientation = excluded.orientation,
                rating = excluded.rating,
                flagged = excluded.flagged,
                rejected = excluded.rejected,
                updated_at_ms = excluded.updated_at_ms",
            params![
                photo.file_path,
                root_dir,
                rel_key,
                photo.filename,
                photo.folder,
                photo.format,
                photo.file_size_bytes as i64,
                photo.modified_ms as i64,
                photo.preview_path,
                photo.width.map(|v| v as i64),
                photo.height.map(|v| v as i64),
                photo.captured_at,
                photo.camera_model,
                photo.shutter_speed,
                photo.aperture,
                photo.iso,
                photo.focal_length,
                photo.lens_model,
                photo.orientation.map(|v| v as i64),
                photo.rating as i64,
                if photo.flagged { 1i64 } else { 0i64 },
                if photo.rejected { 1i64 } else { 0i64 },
                now_epoch_ms() as i64,
            ],
        )
        .map_err(|e| format!("Failed to upsert photo catalog row: {}", e))?;
        Ok(())
    }

    /// Update rating / pick / reject / folder for an indexed photo.
    pub fn update_photo_culling(
        &self,
        file_path: &str,
        rating: u8,
        flagged: bool,
        rejected: bool,
        folder: Option<&str>,
    ) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        if let Some(f) = folder.filter(|s| !s.trim().is_empty()) {
            conn.execute(
                "UPDATE photo_catalog
                 SET rating = ?2, flagged = ?3, rejected = ?4, folder = ?5, updated_at_ms = ?6
                 WHERE file_path = ?1",
                params![
                    file_path,
                    rating.min(5) as i64,
                    if flagged { 1i64 } else { 0i64 },
                    if rejected { 1i64 } else { 0i64 },
                    f.trim(),
                    now_epoch_ms() as i64,
                ],
            )
            .map_err(|e| format!("Failed to update photo culling metadata: {}", e))?;
        } else {
            conn.execute(
                "UPDATE photo_catalog
                 SET rating = ?2, flagged = ?3, rejected = ?4, updated_at_ms = ?5
                 WHERE file_path = ?1",
                params![
                    file_path,
                    rating.min(5) as i64,
                    if flagged { 1i64 } else { 0i64 },
                    if rejected { 1i64 } else { 0i64 },
                    now_epoch_ms() as i64,
                ],
            )
            .map_err(|e| format!("Failed to update photo culling metadata: {}", e))?;
        }
        Ok(())
    }

    pub fn delete_photo(&self, file_path: &str) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "DELETE FROM photo_catalog WHERE file_path = ?1",
            params![file_path],
        )
        .map_err(|e| format!("Failed to delete photo catalog row: {}", e))?;
        Ok(())
    }

    pub fn move_photo_record(
        &self,
        old_path: &str,
        new_path: &str,
        new_rel_key: &str,
        new_folder: &str,
    ) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "UPDATE photo_catalog
             SET file_path = ?2, rel_key = ?3, folder = ?4, updated_at_ms = ?5
             WHERE file_path = ?1",
            params![
                old_path,
                new_path,
                new_rel_key,
                new_folder,
                now_epoch_ms() as i64
            ],
        )
        .map_err(|e| format!("Failed to move photo catalog row: {}", e))?;
        Ok(())
    }

    pub fn list_session_notes(&self) -> Result<BTreeMap<String, String>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare("SELECT session_key, notes FROM session_notes")
            .map_err(|e| format!("Failed to query session notes: {}", e))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(|e| format!("Failed to read session notes: {}", e))?;

        let mut map = BTreeMap::new();
        for row in rows.flatten() {
            map.insert(row.0, row.1);
        }
        Ok(map)
    }

    pub fn save_session_note(&self, session_key: &str, notes: &str) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let trimmed_key = session_key.trim();
        if trimmed_key.is_empty() {
            return Err("Session key cannot be empty.".to_string());
        }
        if notes.trim().is_empty() {
            conn.execute(
                "DELETE FROM session_notes WHERE session_key = ?1",
                params![trimmed_key],
            )
            .map_err(|e| format!("Failed to clear session note: {}", e))?;
        } else {
            conn.execute(
                "INSERT INTO session_notes (session_key, notes, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(session_key) DO UPDATE SET
                    notes = excluded.notes,
                    updated_at_ms = excluded.updated_at_ms",
                params![trimmed_key, notes, now_epoch_ms() as i64],
            )
            .map_err(|e| format!("Failed to save session note: {}", e))?;
        }
        Ok(())
    }

    pub fn append_activity_event(&self, event: &PersistedActivityEvent) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO activity_events
                (id, timestamp, kind, level, title, detail, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.id,
                event.timestamp,
                event.kind,
                event.level,
                event.title,
                event.detail,
                now_epoch_ms() as i64
            ],
        )
        .map_err(|e| format!("Failed to save activity event: {}", e))?;
        // Keep the most recent 200 activity records
        let _ = conn.execute(
            "DELETE FROM activity_events WHERE id NOT IN (
                SELECT id FROM activity_events ORDER BY created_at_ms DESC LIMIT 200
            )",
            [],
        );
        Ok(())
    }

    pub fn list_activity_events(&self, limit: usize) -> Result<Vec<PersistedActivityEvent>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, kind, level, title, detail
                 FROM activity_events
                 ORDER BY created_at_ms DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("Failed to query activity events: {}", e))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 200) as i64], |row| {
                Ok(PersistedActivityEvent {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    kind: row.get(2)?,
                    level: row.get(3)?,
                    title: row.get(4)?,
                    detail: row.get(5)?,
                })
            })
            .map_err(|e| format!("Failed to read activity events: {}", e))?;
        Ok(rows.flatten().collect())
    }

    pub fn append_notification(&self, item: &PersistedNotificationItem) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO notifications
                (id, timestamp, level, title, message, read, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                item.id,
                item.timestamp,
                item.level,
                item.title,
                item.message,
                if item.read { 1i64 } else { 0i64 },
                now_epoch_ms() as i64
            ],
        )
        .map_err(|e| format!("Failed to save notification: {}", e))?;
        let _ = conn.execute(
            "DELETE FROM notifications WHERE id NOT IN (
                SELECT id FROM notifications ORDER BY created_at_ms DESC LIMIT 100
            )",
            [],
        );
        Ok(())
    }

    pub fn list_notifications(&self, limit: usize) -> Result<Vec<PersistedNotificationItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, level, title, message, read
                 FROM notifications
                 ORDER BY created_at_ms DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("Failed to query notifications: {}", e))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 100) as i64], |row| {
                Ok(PersistedNotificationItem {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    level: row.get(2)?,
                    title: row.get(3)?,
                    message: row.get(4)?,
                    read: row.get::<_, i64>(5)? != 0,
                })
            })
            .map_err(|e| format!("Failed to read notifications: {}", e))?;
        Ok(rows.flatten().collect())
    }

    pub fn mark_all_notifications_read(&self) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute("UPDATE notifications SET read = 1 WHERE read = 0", [])
            .map_err(|e| format!("Failed to mark notifications read: {}", e))?;
        Ok(())
    }

    pub fn clear_notifications(&self) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute("DELETE FROM notifications", [])
            .map_err(|e| format!("Failed to clear notifications: {}", e))?;
        Ok(())
    }

    pub fn append_diagnostic_log(&self, record: &LogRecord) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let level_str = match record.level {
            LogLevel::Info => "info",
            LogLevel::Success => "success",
            LogLevel::Warning => "warning",
            LogLevel::Error => "error",
        };
        conn.execute(
            "INSERT INTO diagnostic_logs (timestamp_ms, level, category, message, technical_detail)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                record.timestamp_ms as i64,
                level_str,
                record.category,
                record.message,
                record.technical_detail
            ],
        )
        .map_err(|e| format!("Failed to save diagnostic log: {}", e))?;
        let _ = conn.execute(
            "DELETE FROM diagnostic_logs WHERE id NOT IN (
                SELECT id FROM diagnostic_logs ORDER BY id DESC LIMIT 500
            )",
            [],
        );
        Ok(())
    }

    pub fn list_diagnostic_logs(&self, limit: usize) -> Result<Vec<LogRecord>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp_ms, level, category, message, technical_detail
                 FROM diagnostic_logs
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("Failed to query diagnostic logs: {}", e))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 500) as i64], |row| {
                let level_raw: String = row.get(2)?;
                let level = match level_raw.as_str() {
                    "success" => LogLevel::Success,
                    "warning" => LogLevel::Warning,
                    "error" => LogLevel::Error,
                    _ => LogLevel::Info,
                };
                Ok(LogRecord {
                    id: row.get::<_, i64>(0)?.max(0) as u64,
                    timestamp_ms: row.get::<_, i64>(1)?.max(0) as u64,
                    level,
                    category: row.get(3)?,
                    message: row.get(4)?,
                    technical_detail: row.get(5)?,
                })
            })
            .map_err(|e| format!("Failed to read diagnostic logs: {}", e))?;
        Ok(rows.flatten().collect())
    }

    pub fn clear_diagnostic_logs(&self) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "Database lock poisoned".to_string())?;
        conn.execute("DELETE FROM diagnostic_logs", [])
            .map_err(|e| format!("Failed to clear diagnostic logs: {}", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_settings_photo_catalog_and_session_notes_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!("tetherdesk-db-test-{}", now_epoch_ms()));
        let db_path = temp_dir.join("tetherdesk.db");

        {
            let db = AppDatabase::open_at(&db_path).unwrap();
            db.set_setting("capture_settings", r#"{"captureDir":"D:\\Shoots"}"#)
                .unwrap();
            db.save_session_note("Portraits", "85mm f/1.8 studio strobe")
                .unwrap();

            let photo = SavedPhoto {
                id: "disk:DSC_0001.JPG".to_string(),
                filename: "DSC_0001.JPG".to_string(),
                file_path: r"D:\Shoots\DSC_0001.JPG".to_string(),
                folder: "Session Captures".to_string(),
                format: "JPEG".to_string(),
                file_size_bytes: 2048,
                preview_path: Some(r"D:\Shoots\DSC_0001.JPG".to_string()),
                preview_data_url: None,
                width: Some(4288),
                height: Some(2848),
                captured_at: Some("2026-12-26 10:00:00".to_string()),
                camera_model: Some("NIKON D5000".to_string()),
                shutter_speed: Some("1/250s".to_string()),
                aperture: Some("f/2.8".to_string()),
                iso: Some("ISO 200".to_string()),
                focal_length: Some("50mm".to_string()),
                lens_model: None,
                orientation: Some(1),
                rating: 5,
                flagged: true,
                rejected: false,
                modified_ms: 1_700_000_000_000,
            };
            db.upsert_photo(r"D:\Shoots", "DSC_0001.JPG", &photo).unwrap();
        }

        // Reopen database (simulates app restart) and verify full persistence
        {
            let db = AppDatabase::open_at(&db_path).unwrap();
            assert_eq!(
                db.get_setting("capture_settings").as_deref(),
                Some(r#"{"captureDir":"D:\\Shoots"}"#)
            );
            let notes = db.list_session_notes().unwrap();
            assert_eq!(
                notes.get("Portraits").map(String::as_str),
                Some("85mm f/1.8 studio strobe")
            );
            let cached = db
                .get_cached_photo(r"D:\Shoots\DSC_0001.JPG", 2048, 1_700_000_000_000)
                .expect("cached photo should persist across reopen");
            assert_eq!(cached.rating, 5);
            assert!(cached.flagged);
            assert_eq!(cached.camera_model.as_deref(), Some("NIKON D5000"));

            db.update_photo_culling(r"D:\Shoots\DSC_0001.JPG", 3, false, true, Some("Selects"))
                .unwrap();
            let updated = db
                .get_cached_photo(r"D:\Shoots\DSC_0001.JPG", 2048, 1_700_000_000_000)
                .unwrap();
            assert_eq!(updated.rating, 3);
            assert!(!updated.flagged);
            assert!(updated.rejected);
            assert_eq!(updated.folder, "Selects");

            db.delete_photo(r"D:\Shoots\DSC_0001.JPG").unwrap();
            assert!(
                db.get_cached_photo(r"D:\Shoots\DSC_0001.JPG", 2048, 1_700_000_000_000)
                    .is_none()
            );
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }
}

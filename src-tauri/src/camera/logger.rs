use std::time::{SystemTime, UNIX_EPOCH};

use super::types::{LogLevel, LogRecord};

const MAX_LOG_ENTRIES: usize = 200;

pub struct CameraLogger {
    next_id: u64,
    entries: Vec<LogRecord>,
}

impl CameraLogger {
    pub fn new() -> Self {
        #[cfg(not(test))]
        let entries = crate::db::shared_db()
            .and_then(|db| db.list_diagnostic_logs(MAX_LOG_ENTRIES).ok())
            .unwrap_or_default();
        #[cfg(test)]
        let entries: Vec<LogRecord> = Vec::new();

        let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        Self { next_id, entries }
    }

    pub fn log(
        &mut self,
        level: LogLevel,
        category: impl Into<String>,
        message: impl Into<String>,
        technical_detail: Option<String>,
    ) {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let record = LogRecord {
            id: self.next_id,
            timestamp_ms,
            level,
            category: category.into(),
            message: message.into(),
            technical_detail,
        };
        self.next_id += 1;

        #[cfg(not(test))]
        if let Some(db) = crate::db::shared_db() {
            let _ = db.append_diagnostic_log(&record);
        }

        self.entries.insert(0, record);
        if self.entries.len() > MAX_LOG_ENTRIES {
            self.entries.truncate(MAX_LOG_ENTRIES);
        }
    }

    pub fn entries(&self) -> Vec<LogRecord> {
        self.entries.clone()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        #[cfg(not(test))]
        if let Some(db) = crate::db::shared_db() {
            let _ = db.clear_diagnostic_logs();
        }
    }
}

impl Default for CameraLogger {
    fn default() -> Self {
        Self::new()
    }
}

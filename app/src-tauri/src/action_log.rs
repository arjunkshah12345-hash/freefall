use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub at_ms: u64,
    pub kind: String,
    pub detail: String,
}

#[derive(Clone, Default)]
pub struct ActionLog {
    inner: Arc<Mutex<Vec<LogEntry>>>,
}

impl ActionLog {
    pub fn push(&self, kind: impl Into<String>, detail: impl Into<String>) {
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.inner.lock().push(LogEntry {
            at_ms,
            kind: kind.into(),
            detail: detail.into(),
        });
    }

    pub fn list(&self) -> Vec<LogEntry> {
        self.inner.lock().clone()
    }

    pub fn clear(&self) {
        self.inner.lock().clear();
    }
}
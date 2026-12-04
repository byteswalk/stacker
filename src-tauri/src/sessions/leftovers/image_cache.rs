//! Screenshot measurements per transcript, kept on disk: measuring means reading every
//! transcript (gigabytes), and most of them never change again.

use super::slim::{self, Measure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    path: String,
    len: u64,
    modified: u64,
    bytes: u64,
    images: u64,
    shrinkable: u64,
    estimate: u64,
}

static CACHE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

fn file() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("stacker-test-space-images.json");
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stacker")
        .join("space-images.json")
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some((meta.len(), modified))
}

/// What `slim::measure` says about the transcript, from the cache when it has not changed.
pub fn images_in(path: &Path) -> Measure {
    let Some((len, modified)) = stamp(path) else {
        return Measure::default();
    };
    let key = path.to_string_lossy().to_lowercase();
    let Ok(mut guard) = CACHE.lock() else {
        return slim::measure(path).unwrap_or_default();
    };
    let map = guard.get_or_insert_with(|| {
        std::fs::read(file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    });
    if let Some(e) = map.get(&key).filter(|e| e.len == len && e.modified == modified) {
        return Measure {
            bytes: e.bytes,
            images: e.images,
            shrinkable: e.shrinkable,
            estimate: e.estimate,
        };
    }
    drop(guard);
    let Ok(found) = slim::measure(path) else {
        return Measure::default();
    };
    if let Ok(mut guard) = CACHE.lock() {
        guard.get_or_insert_with(HashMap::new).insert(
            key,
            Entry {
                path: path.to_string_lossy().into_owned(),
                len,
                modified,
                bytes: found.bytes,
                images: found.images,
                shrinkable: found.shrinkable,
                estimate: found.estimate,
            },
        );
    }
    found
}

/// Writes the cache back, dropping transcripts that are gone.
pub fn save() {
    let Ok(mut guard) = CACHE.lock() else { return };
    let Some(map) = guard.as_mut() else { return };
    map.retain(|_, e| Path::new(&e.path).exists());
    if let Some(parent) = file().parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(map) {
        let temp = file().with_extension("json.tmp");
        if std::fs::write(&temp, bytes).is_ok() {
            let _ = std::fs::rename(temp, file());
        }
    }
}

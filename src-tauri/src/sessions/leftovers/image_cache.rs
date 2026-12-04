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

/// The cache as saved on disk; empty when there is none.
fn load() -> HashMap<String, Entry> {
    std::fs::read(file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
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
    let map = guard.get_or_insert_with(load);
    if let Some(e) = map
        .get(&key)
        .filter(|e| e.len == len && e.modified == modified)
    {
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
        guard.get_or_insert_with(load).insert(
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

/// Records that slimming the transcript as it is now frees nothing more, so the next scan does
/// not offer it again. The mark goes when the file changes.
pub fn mark_spent(path: &Path) {
    let Some((len, modified)) = stamp(path) else {
        return;
    };
    let key = path.to_string_lossy().to_lowercase();
    let known = CACHE.lock().ok().and_then(|mut guard| {
        guard
            .get_or_insert_with(load)
            .get(&key)
            .filter(|e| e.len == len && e.modified == modified)
            .cloned()
    });
    let entry = match known {
        Some(entry) => entry,
        None => {
            let Ok(found) = slim::measure(path) else {
                return;
            };
            Entry {
                path: path.to_string_lossy().into_owned(),
                len,
                modified,
                bytes: found.bytes,
                images: found.images,
                shrinkable: 0,
                estimate: 0,
            }
        }
    };
    if let Ok(mut guard) = CACHE.lock() {
        guard.get_or_insert_with(load).insert(
            key,
            Entry {
                shrinkable: 0,
                estimate: 0,
                ..entry
            },
        );
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use base64ct::{Base64, Encoding};

    fn big_png() -> String {
        let img = image::ImageBuffer::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        Base64::encode_string(&out)
    }

    #[test]
    fn a_transcript_marked_spent_is_not_offered_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spent.jsonl");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, big_png());
        std::fs::write(&path, format!("{line}\n")).unwrap();
        assert_eq!(images_in(&path).shrinkable, 1);
        mark_spent(&path);
        let after = images_in(&path);
        assert_eq!((after.images, after.shrinkable, after.estimate), (1, 0, 0));
        std::fs::write(&path, format!("{line}\n{{\"t\":1}}\n")).unwrap();
        assert_eq!(images_in(&path).shrinkable, 1);
    }
}

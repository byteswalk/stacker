//! Codex compresses old rollouts to `<name>.jsonl.zst` but its thread database keeps naming
//! `<name>.jsonl`. Every reader goes through here so both spellings open.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// The file a recorded rollout path really is now: the path itself, or its `.zst` when Codex
/// compressed it. The `\\?\` prefix Codex stores is dropped.
pub fn resolve(path: &str) -> String {
    let path = path.trim_start_matches(r"\\?\");
    if path.is_empty() || Path::new(path).exists() {
        return path.to_string();
    }
    let packed = format!("{path}.zst");
    if Path::new(&packed).is_file() {
        packed
    } else {
        path.to_string()
    }
}

pub fn is_zst(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zst"))
}

/// The rollout's lines, decompressed on the fly when it is a `.zst`.
pub fn open(path: &Path) -> std::io::Result<Box<dyn BufRead + Send>> {
    let file = File::open(path)?;
    if is_zst(path) {
        Ok(Box::new(BufReader::with_capacity(
            1 << 20,
            zstd::Decoder::new(file)?,
        )))
    } else {
        Ok(Box::new(BufReader::with_capacity(1 << 20, file)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_missing_rollout_resolves_to_its_compressed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("rollout-1.jsonl");
        let packed = dir.path().join("rollout-1.jsonl.zst");
        std::fs::write(
            &packed,
            zstd::encode_all(&b"{\"a\":1}\n{\"b\":2}\n"[..], 3).unwrap(),
        )
        .unwrap();
        let resolved = resolve(&plain.to_string_lossy());
        assert_eq!(resolved, packed.to_string_lossy());
        let lines: Vec<String> = open(Path::new(&resolved))
            .unwrap()
            .lines()
            .map(Result::unwrap)
            .collect();
        assert_eq!(lines, vec!["{\"a\":1}", "{\"b\":2}"]);
    }

    #[test]
    fn a_present_rollout_and_the_long_path_prefix_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("rollout-2.jsonl");
        File::create(&plain).unwrap().write_all(b"x\n").unwrap();
        let long = format!(r"\\?\{}", plain.display());
        assert_eq!(resolve(&long), plain.to_string_lossy());
        assert_eq!(open(&plain).unwrap().lines().count(), 1);
    }
}

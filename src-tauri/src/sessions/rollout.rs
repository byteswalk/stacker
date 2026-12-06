//! Codex compresses old rollouts to `<name>.jsonl.zst` but its thread database keeps naming
//! `<name>.jsonl`. Every reader goes through here so both spellings open.

use std::fs::File;
use std::io::{BufRead, BufReader, Error, ErrorKind, Read};
use std::path::Path;

/// Maximum single-line length accepted from a rollout (64 MiB).
///
/// There is deliberately no cap on the total decompressed size: readers that only want a
/// prefix (`transcript::read`, which wraps the reader in `.take(MAX_FILE)`) stop on their own,
/// and export/slim stream the whole file. What a `.zst` bomb can still do is hand one endless
/// line to a line-based caller, so the cap is per line. It applies to `read_until`,
/// `split` and `read_line`/`lines()` (all overridden below); plain `Read::read` (export's
/// byte copy, `transcript`'s `take`) is unbounded and line-agnostic by design.
const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

struct BoundedLineReader<R> {
    inner: R,
    line_bytes: usize,
    max_line_bytes: usize,
}

impl<R: Read> Read for BoundedLineReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: BufRead> BufRead for BoundedLineReader<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }

    fn read_until(&mut self, byte: u8, buf: &mut Vec<u8>) -> std::io::Result<usize> {
        let mut total = 0usize;
        loop {
            let (done, used) = {
                let available = self.inner.fill_buf()?;
                if available.is_empty() {
                    return Ok(total);
                }
                match available.iter().position(|&b| b == byte) {
                    Some(i) => {
                        let take = i + 1;
                        if self.line_bytes.saturating_add(take) > self.max_line_bytes {
                            return Err(Error::new(
                                ErrorKind::InvalidData,
                                "E_LINE_LIMIT: rollout line exceeds length limit",
                            ));
                        }
                        buf.extend_from_slice(&available[..take]);
                        self.line_bytes = 0;
                        (true, take)
                    }
                    None => {
                        let take = available.len();
                        if self.line_bytes.saturating_add(take) > self.max_line_bytes {
                            return Err(Error::new(
                                ErrorKind::InvalidData,
                                "E_LINE_LIMIT: rollout line exceeds length limit",
                            ));
                        }
                        buf.extend_from_slice(available);
                        self.line_bytes = self.line_bytes.saturating_add(take);
                        (false, take)
                    }
                }
            };
            self.inner.consume(used);
            total += used;
            if done {
                return Ok(total);
            }
        }
    }

    // std's default `read_line` (and so `lines()`) goes through a free function, not the
    // overridden `read_until`, so route it here to keep the line cap.
    fn read_line(&mut self, buf: &mut String) -> std::io::Result<usize> {
        let mut bytes = Vec::new();
        let n = self.read_until(b'\n', &mut bytes)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")
        })?;
        buf.push_str(&text);
        Ok(n)
    }
}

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

fn open_with_limits(
    path: &Path,
    max_line_bytes: usize,
) -> std::io::Result<Box<dyn BufRead + Send>> {
    let file = File::open(path)?;
    if is_zst(path) {
        Ok(Box::new(BoundedLineReader {
            inner: BufReader::with_capacity(1 << 20, zstd::Decoder::new(file)?),
            line_bytes: 0,
            max_line_bytes,
        }))
    } else {
        Ok(Box::new(BoundedLineReader {
            inner: BufReader::with_capacity(1 << 20, file),
            line_bytes: 0,
            max_line_bytes,
        }))
    }
}

/// The rollout's lines, decompressed on the fly when it is a `.zst`.
pub fn open(path: &Path) -> std::io::Result<Box<dyn BufRead + Send>> {
    open_with_limits(path, MAX_LINE_BYTES)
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

    #[test]
    fn a_large_zst_reads_whole_and_only_an_oversized_line_errors() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.jsonl.zst");
        // 64 KiB of short lines: far above the line cap used below, so a total cap would trip.
        let payload = "x".repeat(255) + "\n";
        let payload = payload.repeat(256);
        std::fs::write(&big, zstd::encode_all(payload.as_bytes(), 3).unwrap()).unwrap();
        let r = open_with_limits(&big, 1024).unwrap();
        assert_eq!(r.lines().map(Result::unwrap).count(), 256);
        // A prefix reader (transcript's `.take`) stops on its own without an error.
        let mut prefix = Vec::new();
        open_with_limits(&big, 1024)
            .unwrap()
            .take(4096)
            .read_to_end(&mut prefix)
            .unwrap();
        assert_eq!(prefix.len(), 4096);

        let bomb = dir.path().join("bomb.jsonl.zst");
        let payload = "a".repeat(2048) + "\n";
        std::fs::write(&bomb, zstd::encode_all(payload.as_bytes(), 3).unwrap()).unwrap();
        let mut line = Vec::new();
        let err = open_with_limits(&bomb, 512)
            .unwrap()
            .read_until(b'\n', &mut line)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("E_LINE_LIMIT"), "{err}");
        // `lines()` goes through `read_line`, which must hit the same cap.
        let err = open_with_limits(&bomb, 512)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .unwrap_err();
        assert!(err.to_string().contains("E_LINE_LIMIT"), "{err}");
        let mut split = open_with_limits(&bomb, 512).unwrap().split(b'\n');
        assert!(split.next().unwrap().is_err());
    }
}

//! Shrinks the screenshots in a finished session's transcript and keeps everything else.
//!
//! Each embedded image (Codex's `data:image/<type>;base64,…`, Claude's `"media_type":
//! "image/<type>","data":"…"`) is scaled down to the size the model is sent anyway (Claude:
//! long edge 1568; OpenAI: fit in 2048×2048, then short edge 768), in the same format, so the
//! session reads and resumes as before. Only the base64 text changes; nothing is parsed and
//! written back, so key order, spacing and every other byte stay as the client wrote them.

use base64ct::{Base64, Encoding};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::ImageFormat;
use regex::bytes::{Captures, Regex};
use std::fs;
use std::io::{BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

/// Shorter images are left alone: icons cost nothing and a short run may not be an image.
const MIN_IMAGE: usize = 2048;
const ZSTD_LEVEL: i32 = 3;

/// Whose limits an image was stored under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fit {
    Claude,
    Codex,
}

/// The size the model is sent, or `None` when the image is already no bigger.
fn target(fit: Fit, width: u32, height: u32) -> Option<(u32, u32)> {
    let (w, h) = (width as f64, height as f64);
    let scale = match fit {
        Fit::Claude => (1568.0 / w.max(h)).min(1.0),
        Fit::Codex => {
            let fitted = (2048.0 / w.max(h)).min(1.0);
            fitted * (768.0 / (w.min(h) * fitted)).min(1.0)
        }
    };
    if scale >= 1.0 {
        return None;
    }
    Some((
        ((w * scale).round() as u32).max(1),
        ((h * scale).round() as u32).max(1),
    ))
}

/// The image scaled down and re-encoded in its own format, as base64; `None` when it is not
/// worth it (small, unsupported, undecodable, or saving under a fifth).
fn shrink(kind: &[u8], run: &[u8], fit: Fit) -> Option<Vec<u8>> {
    if run.len() < MIN_IMAGE {
        return None;
    }
    let format = match kind.to_ascii_lowercase().as_slice() {
        b"png" => ImageFormat::Png,
        b"jpeg" | b"jpg" => ImageFormat::Jpeg,
        _ => return None,
    };
    let raw = Base64::decode_vec(std::str::from_utf8(run).ok()?).ok()?;
    // Decoding a huge image can eat gigabytes: read the header first and leave it alone.
    let (hw, hh) = header_size(&raw, format)?;
    if !pixels_ok(hw, hh) {
        return None;
    }
    let img = image::load_from_memory_with_format(&raw, format).ok()?;
    let (w, h) = target(fit, img.width(), img.height())?;
    let small = img.resize_exact(w, h, FilterType::CatmullRom);
    let mut out = Vec::new();
    match format {
        ImageFormat::Png => small
            .write_with_encoder(PngEncoder::new_with_quality(
                &mut out,
                CompressionType::Best,
                PngFilter::Adaptive,
            ))
            .ok()?,
        _ => image::DynamicImage::ImageRgb8(small.to_rgb8())
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85))
            .ok()?,
    }
    let encoded = Base64::encode_string(&out).into_bytes();
    (encoded.len() * 5 <= run.len() * 4).then_some(encoded)
}

fn data_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"data:image/([A-Za-z0-9.+-]{1,16});base64,([A-Za-z0-9+/=]{64,})").unwrap()
    })
}

fn media_then_data() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""media_type":"image/([A-Za-z0-9.+-]{1,16})","data":"([A-Za-z0-9+/=]{64,})""#)
            .unwrap()
    })
}

fn data_then_media() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#""data":"([A-Za-z0-9+/=]{64,})","media_type":"image/([A-Za-z0-9.+-]{1,16})""#)
            .unwrap()
    })
}

/// Screenshots found (`measure`) or bytes saved (`compress_line`, `slim_file`), and how many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saving {
    pub bytes: u64,
    pub images: u64,
}

impl Saving {
    fn add(&mut self, other: Saving) {
        self.bytes += other.bytes;
        self.images += other.images;
    }
}

fn may_hold_images(line: &[u8]) -> bool {
    memchr(line, b"base64,") || memchr(line, b"\"media_type\":\"image/")
}

/// One line with its screenshots shrunk, and what that saved; `None` when nothing changes.
pub fn compress_line(line: &[u8]) -> Option<(Vec<u8>, Saving)> {
    if !may_hold_images(line) {
        return None;
    }
    let mut saving = Saving::default();
    let mut swap = |run: &[u8], kind: &[u8], fit: Fit| -> Option<Vec<u8>> {
        let small = shrink(kind, run, fit)?;
        saving.add(Saving {
            bytes: (run.len() - small.len()) as u64,
            images: 1,
        });
        Some(small)
    };
    let mut out = data_url()
        .replace_all(line, |c: &Captures| match swap(&c[2], &c[1], Fit::Codex) {
            Some(small) => [&b"data:image/"[..], &c[1], b";base64,", &small].concat(),
            None => c[0].to_vec(),
        })
        .into_owned();
    out = media_then_data()
        .replace_all(&out, |c: &Captures| match swap(&c[2], &c[1], Fit::Claude) {
            Some(small) => [
                &br#""media_type":"image/"#[..],
                &c[1],
                br#"","data":""#,
                &small,
                b"\"",
            ]
            .concat(),
            None => c[0].to_vec(),
        })
        .into_owned();
    out = data_then_media()
        .replace_all(&out, |c: &Captures| match swap(&c[1], &c[2], Fit::Claude) {
            Some(small) => [
                &br#""data":""#[..],
                &small,
                br#"","media_type":"image/"#,
                &c[2],
                b"\"",
            ]
            .concat(),
            None => c[0].to_vec(),
        })
        .into_owned();
    if saving.images == 0 {
        return None;
    }
    // A line the client wrote as JSON stays JSON; one that was not (a torn last line) is
    // left exactly as it was.
    if serde_json::from_slice::<serde::de::IgnoredAny>(trim_line_end(line)).is_err()
        || serde_json::from_slice::<serde::de::IgnoredAny>(trim_line_end(&out)).is_err()
    {
        return None;
    }
    Some((out, saving))
}

fn trim_line_end(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && matches!(line[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &line[..end]
}

fn memchr(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// What a transcript's screenshots are and what shrinking them would roughly save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    /// Base64 bytes of every screenshot found (at least `MIN_IMAGE`).
    pub bytes: u64,
    pub images: u64,
    /// Screenshots `target` would make smaller (PNG/JPEG only, bigger than the model's size).
    pub shrinkable: u64,
    /// Rough bytes saved: the run length times the share of pixels dropped, summed.
    pub estimate: u64,
}

impl Measure {
    fn note(&mut self, kind: &[u8], run: &[u8], fit: Fit) {
        if run.len() < MIN_IMAGE {
            return;
        }
        self.bytes += run.len() as u64;
        self.images += 1;
        let format = match kind.to_ascii_lowercase().as_slice() {
            b"png" => ImageFormat::Png,
            b"jpeg" | b"jpg" => ImageFormat::Jpeg,
            _ => return,
        };
        let Some((w, h)) = dimensions(run, format) else {
            return;
        };
        if !pixels_ok(w, h) {
            return;
        }
        if let Some((nw, nh)) = target(fit, w, h) {
            let kept = (nw as f64 * nh as f64) / (w as f64 * h as f64);
            // `shrink` throws away results saving under a fifth, so those are not offered.
            if 1.0 - kept >= 0.2 {
                self.shrinkable += 1;
                self.estimate += (run.len() as f64 * (1.0 - kept)) as u64;
            }
        }
    }
}

/// Decodes at most `max_b64_bytes` (aligned to 4-byte Base64 quantum) from `run`.
fn decode_b64_prefix(run: &[u8], max_b64_bytes: usize) -> Option<Vec<u8>> {
    let slice = if run.len() <= max_b64_bytes {
        run
    } else {
        let aligned = max_b64_bytes - (max_b64_bytes % 4);
        &run[..aligned]
    };
    Base64::decode_vec(std::str::from_utf8(slice).ok()?).ok()
}

/// An image's size from its header, without decoding the pixels or the full Base64 body.
fn dimensions(run: &[u8], format: ImageFormat) -> Option<(u32, u32)> {
    match format {
        ImageFormat::Png => {
            // PNG signature (8B) + IHDR length/type/width/height (16B) = 24 bytes = 32 Base64 chars.
            let raw = decode_b64_prefix(run, 32)?;
            if raw.len() >= 24 && &raw[0..8] == b"\x89PNG\r\n\x1a\n" && &raw[12..16] == b"IHDR" {
                let w = u32::from_be_bytes([raw[16], raw[17], raw[18], raw[19]]);
                let h = u32::from_be_bytes([raw[20], raw[21], raw[22], raw[23]]);
                return Some((w, h));
            }
            let full = Base64::decode_vec(std::str::from_utf8(run).ok()?).ok()?;
            header_size(&full, format)
        }
        ImageFormat::Jpeg => {
            // 64 KiB raw ≈ 87,384 Base64 chars; covers almost all JPEG headers without full decode.
            const JPEG_PREFIX_B64: usize = 87_384;
            if let Some(raw) = decode_b64_prefix(run, JPEG_PREFIX_B64) {
                if let Some(dims) = header_size(&raw, format) {
                    return Some(dims);
                }
            }
            if run.len() <= JPEG_PREFIX_B64 {
                return None;
            }
            let full = Base64::decode_vec(std::str::from_utf8(run).ok()?).ok()?;
            header_size(&full, format)
        }
        _ => {
            let raw = Base64::decode_vec(std::str::from_utf8(run).ok()?).ok()?;
            header_size(&raw, format)
        }
    }
}

fn header_size(raw: &[u8], format: ImageFormat) -> Option<(u32, u32)> {
    image::ImageReader::with_format(std::io::Cursor::new(raw), format)
        .into_dimensions()
        .ok()
}

/// Pictures beyond this many pixels are never decoded.
const MAX_PIXELS: u64 = 50_000_000;

fn pixels_ok(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) <= MAX_PIXELS
}

/// How many screenshots a transcript holds, how many could shrink and by roughly how much,
/// without changing it.
pub fn measure(path: &Path) -> std::io::Result<Measure> {
    let mut reader = crate::sessions::rollout::open(path)?;
    let mut line = Vec::new();
    let mut total = Measure::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if !may_hold_images(&line) {
            continue;
        }
        for c in data_url().captures_iter(&line) {
            total.note(&c[1], &c[2], Fit::Codex);
        }
        for c in media_then_data().captures_iter(&line) {
            total.note(&c[1], &c[2], Fit::Claude);
        }
        for c in data_then_media().captures_iter(&line) {
            total.note(&c[2], &c[1], Fit::Claude);
        }
    }
    Ok(total)
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn rewrite(reader: &mut dyn BufRead, writer: &mut dyn Write) -> Result<Saving, String> {
    let mut total = Saving::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .read_until(b'\n', &mut line)
            .map_err(crate::sessions::err)?
            == 0
        {
            break;
        }
        match compress_line(&line) {
            Some((smaller, saving)) => {
                total.add(saving);
                writer.write_all(&smaller)
            }
            None => writer.write_all(&line),
        }
        .map_err(crate::sessions::err)?;
    }
    Ok(total)
}

/// Rewrites one transcript with its screenshots shrunk. The new file is written beside the
/// old one and swapped in only when the old one did not change meanwhile; it keeps the old
/// write time, so the session does not jump to the top of the client's list. A `.zst`
/// rollout is written compressed again and kept only when it came out smaller.
pub fn slim_file(path: &Path) -> Result<Saving, String> {
    let before = stamp(path).ok_or("E_PATH")?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = PathBuf::from(format!(
        "{}.stacker-slim-{}-{}",
        path.display(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // A name nobody else holds: a file already there is not ours to write over or remove.
    let out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| format!("E_DELETE: {e}"))?;
    let result = (|| -> Result<Saving, String> {
        let mut reader =
            crate::sessions::rollout::open(path).map_err(|_| "E_IN_USE".to_string())?;
        let (total, file) = if crate::sessions::rollout::is_zst(path) {
            let mut enc = zstd::Encoder::new(out, ZSTD_LEVEL).map_err(crate::sessions::err)?;
            let total = rewrite(&mut reader, &mut enc)?;
            (total, enc.finish().map_err(crate::sessions::err)?)
        } else {
            let mut writer = BufWriter::with_capacity(1 << 20, out);
            let total = rewrite(&mut reader, &mut writer)?;
            (total, writer.into_inner().map_err(crate::sessions::err)?)
        };
        file.sync_all().map_err(crate::sessions::err)?;
        let _ = file.set_modified(before.1);
        let written = file.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
        drop(file);
        if total.images == 0 || written >= before.0 {
            return Ok(Saving::default());
        }
        // Written to while it was being read: the client is using it, try another time.
        if stamp(path) != Some(before) {
            return Err("E_IN_USE".into());
        }
        fs::rename(&temp, path).map_err(|_| "E_IN_USE".to_string())?;
        Ok(Saving {
            bytes: before.0 - written,
            images: total.images,
        })
    })();
    let _ = fs::remove_file(&temp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64ct::{Base64, Encoding};
    use image::{ImageBuffer, Rgb};

    fn png(width: u32, height: u32) -> String {
        let img = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        Base64::encode_string(&out)
    }

    fn size_of_b64(b64: &str) -> (u32, u32) {
        let raw = Base64::decode_vec(b64).unwrap();
        let img = image::load_from_memory(&raw).unwrap();
        (img.width(), img.height())
    }

    fn data_url_of(line: &str) -> String {
        let start = line.find("base64,").unwrap() + 7;
        let end = start + line[start..].find('"').unwrap();
        line[start..end].to_string()
    }

    #[test]
    fn a_codex_screenshot_is_fitted_to_what_the_model_is_sent() {
        let line = format!(
            r#"{{"type":"response_item","payload":{{"content":[{{"type":"input_image","image_url":"data:image/png;base64,{}"}}]}}}}"#,
            png(3000, 2000)
        ) + "\n";
        let (out, saving) = compress_line(line.as_bytes()).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.ends_with('\n'));
        serde_json::from_str::<serde_json::Value>(out.trim_end()).unwrap();
        assert_eq!(size_of_b64(&data_url_of(&out)), (1152, 768));
        assert_eq!(saving.images, 1);
        assert!(saving.bytes > 0);
    }

    #[test]
    fn a_claude_screenshot_keeps_a_long_edge_of_1568() {
        let b64 = png(2400, 1200);
        let line = format!(
            r#"{{"message":{{"content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{b64}"}}}}]}}}}"#
        );
        let (out, _) = compress_line(line.as_bytes()).unwrap();
        let out = String::from_utf8(out).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let data = v["message"]["content"][0]["source"]["data"]
            .as_str()
            .unwrap();
        assert_eq!(size_of_b64(data), (1568, 784));
    }

    #[test]
    fn a_screenshot_already_small_enough_is_left_alone() {
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(1200, 700));
        assert!(compress_line(line.as_bytes()).is_none());
    }

    #[test]
    fn an_image_with_too_many_pixels_is_not_decoded() {
        assert!(pixels_ok(7000, 7000));
        assert!(!pixels_ok(8000, 7000));
        assert!(!pixels_ok(u32::MAX, u32::MAX));
        // A 10000x10000 PNG header with no pixel data must be skipped, not decoded.
        let mut raw = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        raw.extend_from_slice(b"IHDR");
        raw.extend_from_slice(&10_000u32.to_be_bytes());
        raw.extend_from_slice(&10_000u32.to_be_bytes());
        raw.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        raw.resize(MIN_IMAGE + 10, 0);
        let run = Base64::encode_string(&raw).into_bytes();
        assert!(shrink(b"png", &run, Fit::Codex).is_none());
    }

    #[test]
    fn a_torn_line_is_left_alone() {
        let line = format!(r#"{{"u":"data:image/png;base64,{}""#, png(3000, 2000));
        assert!(compress_line(line.as_bytes()).is_none());
    }

    #[test]
    fn measure_counts_screenshots_without_changing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(3000, 2000));
        std::fs::write(&path, format!("{line}\n{{\"t\":1}}\n")).unwrap();
        let before = std::fs::read(&path).unwrap();
        let found = measure(&path).unwrap();
        assert_eq!(found.images, 1);
        assert_eq!(found.shrinkable, 1);
        assert!(found.estimate > 0);
        assert!(found.bytes > 2048);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn an_image_just_over_the_limit_is_not_offered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        // Short edge 800 against 768: the area shrinks by 8 %, which `shrink` would refuse.
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(1000, 800));
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let found = measure(&path).unwrap();
        assert_eq!((found.images, found.shrinkable, found.estimate), (1, 0, 0));
    }

    #[test]
    fn a_compressed_rollout_is_rewritten_and_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl.zst");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(3000, 2000));
        let text = format!("{line}\n{{\"t\":1}}\n");
        std::fs::write(&path, zstd::encode_all(text.as_bytes(), 3).unwrap()).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();
        let saving = slim_file(&path).unwrap();
        assert_eq!(saving.images, 1);
        assert!(std::fs::metadata(&path).unwrap().len() < before);
        let after =
            String::from_utf8(zstd::decode_all(std::fs::File::open(&path).unwrap()).unwrap())
                .unwrap();
        assert_eq!(after.lines().count(), 2);
        assert!(after.ends_with("{\"t\":1}\n"));
    }

    #[test]
    fn a_plain_rollout_keeps_its_line_count_and_write_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(3000, 2000));
        std::fs::write(&path, format!("{line}\n{{\"t\":1}}\n")).unwrap();
        let when =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
        slim_file(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after.lines().count(), 2);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), when);
    }

    #[test]
    fn a_transcript_already_shrunk_has_nothing_left_to_shrink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(3000, 2000));
        std::fs::write(&path, format!("{line}\n{{\"t\":1}}\n")).unwrap();
        slim_file(&path).unwrap();
        let found = measure(&path).unwrap();
        assert_eq!(found.images, 1);
        assert_eq!(found.shrinkable, 0);
        assert_eq!(found.estimate, 0);
    }

    #[test]
    fn png_dimensions_reads_header_without_full_base64_decode() {
        let encoded = png(1920, 1080);
        // Corrupt everything after the first 32 Base64 bytes: if full decode were used, this would fail.
        let mut prefix_only = encoded[..32].to_string();
        prefix_only.push_str("!!!not-valid-base64!!!");
        assert_eq!(
            dimensions(prefix_only.as_bytes(), ImageFormat::Png),
            Some((1920, 1080))
        );
    }
}

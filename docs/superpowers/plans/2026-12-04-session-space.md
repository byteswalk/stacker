# 会话空间 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the 会话数据 page's 残留 tab with a card-based 空间 tab. It shows each Claude Code / Codex / Antigravity session's own space next to the project space several sessions share, and cleans either kind safely.

**Architecture:** Evolve the existing `sessions::leftovers` backend rather than starting a parallel module:
- Keep its preview-token / fresh-scan / verify / job engine (`clean.rs`), its settings, its daily auto run, and its line-by-line transcript rewriter.
- Replace three parts:
  - the scan's output becomes two lists, shared cards and session cards;
  - sessions are linked to projects through a new `links.rs`;
  - the rewriter shrinks screenshots instead of swapping them for a 1×1 picture.
- Make Codex's compressed `.jsonl.zst` rollouts readable everywhere first.
- Add an AI review command that can only mark items "keep".
- On the frontend, a new `SpacePanel` replaces `LeftoversPanel`.

**Tech Stack:**
- Backend: Rust (Tauri 2), crates `image` 0.25 (png, jpeg), `zstd` 0.14, `base64ct`, `regex`, `serde_json`.
- Frontend: React 19 + TypeScript, vitest.

**Spec:** `docs/superpowers/specs/2026-12-04-session-space-design.md`

## Global Constraints

- **Agents:** Claude Code, Codex and Antigravity only. Antigravity sessions are shown, never cleaned or deleted.
- **Rules decide what is removable.** AI may only mark an item "建议保留" or add an explanation. It never makes an item removable and never ticks anything.
- **AI runs only when the user clicks.** It uses the external API configured in AI settings (`crate::ai_config::complete`). It sends metadata only: path, size, modified time, session titles, project name, the rule's label, and up to 50 first-level names. Never file contents.
- **Every delete and rewrite re-checks the protection list.**
  - Use `crate::space_analysis::protection::current()` and `Protection::is_protected`.
  - Use `REASON_PROTECTED = "spaceAnalysis.cleanup.reason.protected"`.
  - If the list cannot be read, nothing is cleaned.
- **Nothing in use is cleaned.**
  - A session updated within 3600 s is "正在进行".
  - Its own items are blocked, and so are the items of every project it is linked to.
- **Screenshot compression:**
  - Claude images: long edge ≤ 1568 px.
  - Codex images: fit in 2048×2048, then short edge ≤ 768.
  - Keep the format: PNG is re-encoded with `CompressionType::Best`, JPEG at quality 85. GIF and WEBP are left alone.
  - Replace an image only when the new base64 is ≤ 80 % of the old.
  - Every line must stay valid JSON and the line count must not change.
  - Write to a temp file, swap it in only if the source did not change meanwhile, and keep the old mtime.
- **`.zst` rollouts** are rewritten through zstd level 3, and kept only if the result is smaller.
- **Old release versions** reuse `project_junk`'s release-folder rule (version-named folders under `release`/`releases`). The newest 3 are kept, and they are never ticked by default.
- **Counting:** an item shared by many sessions is counted once in every total.
- **Repo rules:**
  - Reply/UI copy in 简体中文 with English in `src/en.generated.ts`; `npm run check:i18n` must pass.
  - Content keeps 15 px from edges.
  - Build checks: `cargo test --lib`, `cargo clippy --all-targets -- -D warnings`, `npm run typecheck`, `npx vitest run`.
- **Bash on this machine:**
  - Use absolute paths, `git -C D:/Projects/rust/envswitch`, and `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml`.
  - Before `npm`/`npx`, run `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch`.
- **Commits** end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never push.

## File Structure

| File | Responsibility |
|---|---|
| `src-tauri/src/sessions/rollout.rs` (new) | Find and open a Codex rollout that may be `.jsonl.zst` |
| `src-tauri/src/sessions/codex_catalog.rs` | Point sessions at the real file |
| `src-tauri/src/sessions/transcript.rs` | Read through `rollout::open` |
| `src-tauri/src/sessions/leftovers/slim.rs` | Shrink screenshots in place (plain and `.zst`) |
| `src-tauri/src/sessions/leftovers/links.rs` (new) | Which projects each session worked in |
| `src-tauri/src/sessions/leftovers/model.rs` | `SpaceReport`, `SharedSpace`, `SessionSpace` |
| `src-tauri/src/sessions/leftovers/scan.rs` | Build the report: shared cards, session cards, totals |
| `src-tauri/src/sessions/leftovers/image_cache.rs` (new) | Screenshot counts per transcript, kept on disk |
| `src-tauri/src/sessions/leftovers/clean.rs` | Find items in the new report; re-check protection |
| `src-tauri/src/sessions/leftovers/auto.rs` | Daily run over the new report |
| `src-tauri/src/sessions/leftovers/ai.rs` (new) | AI review: keep-only verdicts |
| `src-tauri/src/sessions/leftovers/mod.rs` | Commands |
| `src-tauri/src/project_junk.rs` | `version_of` made `pub(crate)` |
| `src/features/sessions/types.ts`, `api.ts` | New report types and calls |
| `src/features/sessions/spaceView.ts` (+ test) | Pure helpers: related cards, default ticks, totals |
| `src/features/sessions/space/*.tsx` (new) | Overview, cards, item sheet, selection bar, settings |
| `src/features/sessions/SpacePanel.tsx` (new) | The tab |
| `src/features/sessions/LeftoversDialog.tsx` | Confirm dialog copy for compression |
| `src/features/sessions/DeleteDialog.tsx` | Optional note about screenshots not archived |
| `src/features/sessions/SessionCatalog.tsx` | Tab 残留 → 空间 |
| `src/features/sessions/sessions.css` | Card styles |
| `src/en.generated.ts` | English strings |

Removed: `src/features/sessions/LeftoversPanel.tsx`, `LeftoversPanel.test.ts`.

---

### Task 1: Read Codex's compressed rollouts

Codex compresses old rollouts to `rollout-….jsonl.zst`, but `state_5.sqlite` still names the `.jsonl` path. On this machine 785 of 803 such paths are missing.

**Files:**
- Create: `src-tauri/src/sessions/rollout.rs`
- Modify: `src-tauri/Cargo.toml` (`[dependencies]`)
- Modify: `src-tauri/src/sessions/mod.rs` (add `pub mod rollout;`)
- Modify: `src-tauri/src/sessions/codex_catalog.rs` (the two `path:` / `bytes:` sites near lines 210 and 244)
- Modify: `src-tauri/src/sessions/transcript.rs` (`read`, line 134; `contains`, line 187)

**Interfaces:**
- Produces:
  - `crate::sessions::rollout::resolve(path: &str) -> String`
  - `crate::sessions::rollout::is_zst(path: &Path) -> bool`
  - `crate::sessions::rollout::open(path: &Path) -> std::io::Result<Box<dyn std::io::BufRead + Send>>`

- [ ] **Step 1: Add the crates**

In `src-tauri/Cargo.toml` `[dependencies]`, after `flate2 = "1"`:

```toml
zstd = "0.14"
image = { version = "0.25", default-features = false, features = ["png", "jpeg"] }
```

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml check`
Expected: builds. Both crates are already in `Cargo.lock` through `zip` and `tauri`.

- [ ] **Step 2: Write the failing tests**

Create `src-tauri/src/sessions/rollout.rs`:

```rust
//! Codex compresses old rollouts to `<name>.jsonl.zst` but its thread database keeps naming
//! `<name>.jsonl`. Every reader goes through here so both spellings open.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_missing_rollout_resolves_to_its_compressed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("rollout-1.jsonl");
        let packed = dir.path().join("rollout-1.jsonl.zst");
        std::fs::write(&packed, zstd::encode_all(&b"{\"a\":1}\n{\"b\":2}\n"[..], 3).unwrap())
            .unwrap();
        let resolved = resolve(&plain.to_string_lossy());
        assert_eq!(resolved, packed.to_string_lossy());
        let lines: Vec<String> = open(Path::new(&resolved)).unwrap().lines().map(Result::unwrap).collect();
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
```

- [ ] **Step 3: Run the tests to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib rollout`
Expected: FAIL to compile, because `resolve` and `open` are not defined. (Add `pub mod rollout;` to `sessions/mod.rs` first so the module is built.)

- [ ] **Step 4: Implement**

Add above the tests in `rollout.rs`:

```rust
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
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zst"))
}

/// The rollout's lines, decompressed on the fly when it is a `.zst`.
pub fn open(path: &Path) -> std::io::Result<Box<dyn BufRead + Send>> {
    let file = File::open(path)?;
    if is_zst(path) {
        Ok(Box::new(BufReader::with_capacity(1 << 20, zstd::Decoder::new(file)?)))
    } else {
        Ok(Box::new(BufReader::with_capacity(1 << 20, file)))
    }
}
```

- [ ] **Step 5: Use it in the catalog and the transcript reader**

In `codex_catalog.rs`, at both session sites and the child site, replace:

```rust
bytes: file_size(&row.rollout),
path: row.rollout.trim_start_matches(r"\\?\").to_string(),
```

with:

```rust
bytes: file_size(&super::rollout::resolve(&row.rollout)),
path: super::rollout::resolve(&row.rollout),
```

In `transcript.rs`, in `read`:

```rust
let file = fs::File::open(path).map_err(|_| "E_NOT_FOUND".to_string())?;
let mut complete = file.metadata().map(|m| m.len() <= MAX_FILE).unwrap_or(true);
let mut input = BufReader::new(file.take(MAX_FILE));
```

becomes:

```rust
let mut complete = fs::metadata(path).map(|m| m.len() <= MAX_FILE).unwrap_or(true);
let mut input = BufReader::new(
    super::rollout::open(path).map_err(|_| "E_NOT_FOUND".to_string())?.take(MAX_FILE),
);
```

In `contains`:

```rust
let Ok(file) = fs::File::open(path) else {
    return false;
};
let mut input = BufReader::new(file.take(MAX_FILE));
```

becomes:

```rust
let Ok(file) = super::rollout::open(path) else {
    return false;
};
let mut input = BufReader::new(file.take(MAX_FILE));
```

`next_line` already takes `&mut impl BufRead`.

- [ ] **Step 6: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib sessions`
Expected: PASS, including the existing `codex_catalog` and `transcript` tests.

- [ ] **Step 7: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/src/sessions/rollout.rs src-tauri/src/sessions/mod.rs src-tauri/src/sessions/codex_catalog.rs src-tauri/src/sessions/transcript.rs
git -C D:/Projects/rust/envswitch commit -m "fix(sessions): read Codex rollouts it has compressed to .jsonl.zst

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 2: Shrink screenshots instead of replacing them

**Files:**
- Modify: `src-tauri/src/sessions/leftovers/slim.rs` (whole file; its test module is rewritten)
- Modify: `src-tauri/src/project_junk.rs:378` (`fn version_of` → `pub(crate) fn version_of`, used in Task 4)

**Interfaces:**
- Consumes: `crate::sessions::rollout::{open, is_zst}` (Task 1)
- Produces:
  - `slim::Saving { bytes: u64, images: u64 }`, same as now;
  - `slim::measure(path: &Path) -> io::Result<Saving>`, where `bytes` is now the base64 bytes of the screenshots found, not a saving;
  - `slim::compress_line(line: &[u8]) -> Option<(Vec<u8>, Saving)>`, where `bytes` is the bytes saved;
  - `slim::slim_file(path: &Path) -> Result<Saving, String>`: same name, now shrinks; handles `.zst`.

- [ ] **Step 1: Write the failing tests**

Replace the `#[cfg(test)] mod tests` in `slim.rs` with:

```rust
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
        let data = v["message"]["content"][0]["source"]["data"].as_str().unwrap();
        assert_eq!(size_of_b64(data), (1568, 784));
    }

    #[test]
    fn a_screenshot_already_small_enough_is_left_alone() {
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(1200, 700));
        assert!(compress_line(line.as_bytes()).is_none());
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
        assert!(found.bytes > 2048);
        assert_eq!(std::fs::read(&path).unwrap(), before);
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
        let after = String::from_utf8(zstd::decode_all(std::fs::File::open(&path).unwrap()).unwrap()).unwrap();
        assert_eq!(after.lines().count(), 2);
        assert!(after.ends_with("{\"t\":1}\n"));
    }

    #[test]
    fn a_plain_rollout_keeps_its_line_count_and_write_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.jsonl");
        let line = format!(r#"{{"u":"data:image/png;base64,{}"}}"#, png(3000, 2000));
        std::fs::write(&path, format!("{line}\n{{\"t\":1}}\n")).unwrap();
        let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(when).unwrap();
        slim_file(&path).unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after.lines().count(), 2);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), when);
    }
}
```

- [ ] **Step 2: Run the tests to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers::slim`
Expected: FAIL to compile (`compress_line` not found).

- [ ] **Step 3: Implement**

Replace everything above the test module in `slim.rs` with:

```rust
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
    Some((((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1)))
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
            Some(small) => [&br#""media_type":"image/"#[..], &c[1], br#"","data":""#, &small, b"\""].concat(),
            None => c[0].to_vec(),
        })
        .into_owned();
    out = data_then_media()
        .replace_all(&out, |c: &Captures| match swap(&c[1], &c[2], Fit::Claude) {
            Some(small) => [&br#""data":""#[..], &small, br#"","media_type":"image/"#, &c[2], b"\""].concat(),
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

/// How many screenshots a transcript holds and their base64 bytes, without changing it.
pub fn measure(path: &Path) -> std::io::Result<Saving> {
    let mut reader = crate::sessions::rollout::open(path)?;
    let mut line = Vec::new();
    let mut total = Saving::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if !may_hold_images(&line) {
            continue;
        }
        for re in [data_url(), media_then_data()] {
            for c in re.captures_iter(&line) {
                let run = if c[2].len() >= MIN_IMAGE { c[2].len() } else { 0 };
                if run > 0 {
                    total.add(Saving { bytes: run as u64, images: 1 });
                }
            }
        }
        for c in data_then_media().captures_iter(&line) {
            if c[1].len() >= MIN_IMAGE {
                total.add(Saving { bytes: c[1].len() as u64, images: 1 });
            }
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
        if reader.read_until(b'\n', &mut line).map_err(crate::sessions::err)? == 0 {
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
    let temp = PathBuf::from(format!("{}.stacker-slim", path.display()));
    let result = (|| -> Result<Saving, String> {
        let mut reader =
            crate::sessions::rollout::open(path).map_err(|_| "E_IN_USE".to_string())?;
        let out = fs::File::create(&temp).map_err(|e| format!("E_DELETE: {e}"))?;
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
        Ok(Saving { bytes: before.0 - written, images: total.images })
    })();
    let _ = fs::remove_file(&temp);
    result
}
```

Note: `slim_file` now returns the bytes the file actually shrank, so a `.zst` reports real disk savings.

In `project_junk.rs`, change `fn version_of(name: &str)` to `pub(crate) fn version_of(name: &str)`.

- [ ] **Step 4: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected:
- the `slim` tests pass;
- `scan` tests that call `slim::measure` still compile;
- any test asserting the 1×1 swap must be deleted. Search `tests.rs` for `iVBOR` and `1×1`.

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add -A src-tauri/src/sessions/leftovers/slim.rs src-tauri/src/project_junk.rs src-tauri/src/sessions/leftovers/tests.rs
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): shrink screenshots to the size the model is sent instead of dropping them

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 3: Link each session to the projects it worked in

**Files:**
- Create: `src-tauri/src/sessions/leftovers/links.rs`
- Modify: `src-tauri/src/sessions/leftovers/mod.rs` (`pub mod links;`)
- Modify: `src-tauri/src/sessions/leftovers/scan.rs` (`Env` gains `brain: PathBuf`; `Env::system` sets it to `PathBuf::from(&roots.antigravity).join("brain")`; `tests.rs::machine()` sets `brain: root.join("antigravity").join("brain")`)

**Interfaces:**
- Consumes:
  - `scan::{Env, norm, why_skipped}`;
  - `crate::sessions::rollout::open`;
  - `Session { id, agent, native_id, path, project.path }`.
- Produces:
  - `links::project_of(path: &Path, env: &Env) -> Option<PathBuf>`: the nearest folder at or above `path` holding a project marker; `None` past the home folder or protected places;
  - `links::link(sessions: &[Session], env: &Env) -> Vec<(String, Vec<PathBuf>)>`: session id → its project roots, deduplicated, possibly empty.

- [ ] **Step 1: Write the failing tests**

Create `links.rs` with:

```rust
//! Which projects a session worked in. A session opened in a project folder works there; one
//! opened in a folder that only holds projects, and every Antigravity session (it records no
//! folder), works in the projects of the files it read or wrote.

use super::scan::{norm, why_skipped, Env};
use crate::sessions::model::{Agent, Session};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::catalog::tests_support::session;
    use crate::sessions::model::ProjectRef;
    use std::fs;

    fn env(root: &Path) -> Env {
        Env {
            now: 1_800_000_000,
            temp_claude: root.join("temp").join("claude"),
            file_history: root.join("claude").join("file-history"),
            brain: root.join("antigravity").join("brain"),
            home: root.join("home"),
            protected: vec![root.join("claude"), root.join("codex"), root.join("temp"), root.join("antigravity")],
            running: Vec::new(),
        }
    }

    fn project(root: &Path, rel: &str, marker: &str) -> PathBuf {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(marker), "x").unwrap();
        dir
    }

    fn at(agent: Agent, id: &str, cwd: &Path, transcript: &Path) -> Session {
        let mut s = session(id);
        s.agent = agent;
        s.native_id = id.into();
        s.path = transcript.to_string_lossy().into_owned();
        s.project = ProjectRef { key: cwd.to_string_lossy().into_owned(), name: String::new(), path: cwd.to_string_lossy().into_owned(), exists: true };
        s
    }

    #[test]
    fn the_nearest_marked_folder_is_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let outer = project(dir.path(), "work/app", ".git");
        let inner = project(dir.path(), "work/app/engine", "Cargo.toml");
        fs::create_dir_all(inner.join("src")).unwrap();
        assert_eq!(project_of(&inner.join("src").join("main.rs"), &e), Some(inner.clone()));
        assert_eq!(project_of(&outer.join("README.md"), &e), Some(outer));
        assert_eq!(project_of(&dir.path().join("home").join("notes.txt"), &e), None);
    }

    #[test]
    fn a_session_in_a_folder_of_projects_links_to_the_ones_it_touched() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "package.json");
        let b = project(dir.path(), "work/b", "Cargo.toml");
        project(dir.path(), "work/c", "go.mod");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("claude").join("s1.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = |p: &Path| serde_json::json!({"cwd": parent, "message": {"content": [{"type": "tool_use", "name": "Edit", "input": {"file_path": p}}]}}).to_string();
        fs::write(&transcript, format!("{}\n{}\n", line(&a.join("x.ts")), line(&b.join("src").join("y.rs")))).unwrap();
        let links = link(&[at(Agent::Claude, "s1", &parent, &transcript)], &e);
        assert_eq!(links, vec![("s1".to_string(), vec![a, b])]);
    }

    #[test]
    fn a_session_in_a_project_links_to_it_without_reading_the_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", ".git");
        let links = link(&[at(Agent::Codex, "s2", &a, &dir.path().join("missing.jsonl"))], &e);
        assert_eq!(links, vec![("s2".to_string(), vec![a])]);
    }

    #[test]
    fn antigravity_paths_are_decoded_before_use() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "pyproject.toml");
        let log = e.brain.join("g1").join(".system_generated").join("logs").join("transcript.jsonl");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        // Antigravity stores each argument as JSON text inside the JSON.
        let arg = serde_json::to_string(&a.join("main.py").to_string_lossy()).unwrap();
        let line = serde_json::json!({"tool_calls": [{"name": "read_file", "args": {"Path": arg}}]}).to_string();
        fs::write(&log, format!("{line}\n")).unwrap();
        let s = at(Agent::Antigravity, "g1", Path::new(""), &dir.path().join("g1.db"));
        assert_eq!(link(&[s], &e), vec![("g1".to_string(), vec![a])]);
    }
}
```

- [ ] **Step 2: Run the tests to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers::links`
Expected: FAIL to compile (`project_of`, `link`, `Env.brain` missing).

- [ ] **Step 3: Implement**

Add `pub brain: PathBuf,` to `Env` in `scan.rs`, with the doc comment `/// Antigravity's per-conversation folders, holding the tool-call logs.`. Set it in `Env::system` and in `tests.rs::machine()` as stated in Files.

Add above the tests in `links.rs`:

```rust
const MARKERS: &[&str] = &[
    ".git", "Cargo.toml", "package.json", "pyproject.toml", "requirements.txt", "go.mod",
    "pom.xml", "build.gradle", "build.gradle.kts",
];
const MAX_UP: usize = 12;

/// The nearest folder at or above `path` that holds a project marker.
pub fn project_of(path: &Path, env: &Env) -> Option<PathBuf> {
    let mut dir = if path.is_dir() { path.to_path_buf() } else { path.parent()?.to_path_buf() };
    for _ in 0..MAX_UP {
        if why_skipped(&dir, env).is_some() {
            return None;
        }
        if MARKERS.iter().any(|m| dir.join(m).exists()) {
            return Some(dir);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

/// An Antigravity argument is JSON text inside the JSON: `"\"C:\\\\x\""`.
fn decode(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if text.starts_with('"') {
        serde_json::from_str::<String>(text).ok()
    } else {
        Some(text.to_string())
    }
}

fn absolute(text: &str, base: Option<&str>) -> Option<PathBuf> {
    let path = PathBuf::from(text.trim());
    if path.is_absolute() {
        Some(path)
    } else {
        base.map(|b| Path::new(b).join(path))
    }
}

/// The files and folders one transcript says the session touched.
fn touched(session: &Session, env: &Env) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let file = match session.agent {
        Agent::Antigravity => {
            let logs = env.brain.join(&session.native_id).join(".system_generated").join("logs");
            let full = logs.join("transcript_full.jsonl");
            if full.is_file() { full } else { logs.join("transcript.jsonl") }
        }
        _ => PathBuf::from(&session.path),
    };
    let Ok(reader) = crate::sessions::rollout::open(&file) else {
        return found;
    };
    let mut cwd: Option<String> = None;
    for line in reader.split(b'\n').map_while(Result::ok) {
        let interesting = [&b"\"tool_use\""[..], b"\"cwd\"", b"tool_calls", b"function_call", b"custom_tool_call"]
            .iter()
            .any(|needle| line.windows(needle.len()).any(|w| w == *needle));
        if !interesting {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        match session.agent {
            Agent::Claude => {
                if let Some(c) = v.get("cwd").and_then(Value::as_str) {
                    cwd = Some(c.to_string());
                }
                let items = v.pointer("/message/content").and_then(Value::as_array);
                for item in items.into_iter().flatten() {
                    if item.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    for key in ["file_path", "notebook_path", "path"] {
                        if let Some(p) = item.pointer(&format!("/input/{key}")).and_then(Value::as_str) {
                            found.extend(absolute(p, cwd.as_deref()));
                        }
                    }
                }
            }
            Agent::Codex => {
                let payload = v.get("payload").cloned().unwrap_or(Value::Null);
                if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                    cwd = Some(c.to_string());
                }
                let args = payload.get("arguments").or_else(|| payload.get("input")).and_then(Value::as_str).unwrap_or("");
                if payload.get("name").and_then(Value::as_str) == Some("apply_patch") {
                    for rest in args.lines().filter_map(|l| l.strip_prefix("*** Add File: ").or_else(|| l.strip_prefix("*** Update File: "))) {
                        found.extend(absolute(rest, cwd.as_deref()));
                    }
                } else if let Ok(parsed) = serde_json::from_str::<Value>(args) {
                    if let Some(dir) = parsed.get("workdir").and_then(Value::as_str) {
                        found.extend(absolute(dir, cwd.as_deref()));
                    }
                }
            }
            _ => {
                for call in v.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    for key in ["Path", "AbsolutePath", "TargetFile", "Workspace", "Cwd", "DirectoryPath"] {
                        if let Some(p) = call.pointer(&format!("/args/{key}")).and_then(decode) {
                            found.extend(absolute(&p, None));
                        }
                    }
                }
            }
        }
    }
    found
}

type Stamp = (u64, SystemTime);
static TOUCHED: Mutex<Option<HashMap<PathBuf, (Stamp, Vec<PathBuf>)>>> = Mutex::new(None);

/// `touched`, remembered while the transcript stays the same size and age.
fn touched_cached(session: &Session, env: &Env) -> Vec<PathBuf> {
    let key = PathBuf::from(&session.path);
    let stamp = std::fs::metadata(&key).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
    if let (Some(stamp), Ok(guard)) = (stamp, TOUCHED.lock()) {
        if let Some((seen, paths)) = guard.as_ref().and_then(|m| m.get(&key)) {
            if *seen == stamp {
                return paths.clone();
            }
        }
    }
    let paths = touched(session, env);
    if let (Some(stamp), Ok(mut guard)) = (stamp, TOUCHED.lock()) {
        guard.get_or_insert_with(HashMap::new).insert(key, (stamp, paths.clone()));
    }
    paths
}

/// Every Claude, Codex and Antigravity session with the project roots it worked in.
pub fn link(sessions: &[Session], env: &Env) -> Vec<(String, Vec<PathBuf>)> {
    sessions
        .iter()
        .filter(|s| matches!(s.agent, Agent::Claude | Agent::Codex | Agent::Antigravity))
        .map(|s| {
            let cwd = PathBuf::from(&s.project.path);
            let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
            let own = (!s.project.path.is_empty()).then(|| project_of(&cwd, env)).flatten();
            match own {
                Some(root) if s.agent != Agent::Antigravity => {
                    roots.insert(root);
                }
                _ => {
                    let inside_cwd = |p: &Path| s.project.path.is_empty() || norm(p).starts_with(&norm(&cwd));
                    for path in touched_cached(s, env).iter().filter(|p| inside_cwd(p)) {
                        roots.extend(project_of(path, env));
                    }
                    roots.extend(own);
                }
            }
            (s.id.clone(), roots.into_iter().collect())
        })
        .collect()
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/sessions/leftovers
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): link sessions to the projects they worked in, Antigravity included

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 4: Space report — shared cards

**Files:**
- Modify: `src-tauri/src/sessions/leftovers/model.rs`
- Modify: `src-tauri/src/sessions/leftovers/scan.rs` (`scan_with`, `groups`, `Builder`)
- Modify: `src-tauri/src/sessions/leftovers/tests.rs` (adapt to the new shape)

**Interfaces:**
- Consumes:
  - `links::link`, `links::project_of`;
  - `project_junk::{scan, version_of, JunkKind}`;
  - `crate::space_analysis::protection::{Protection, REASON_PROTECTED}`.
- Produces:
  - in `model.rs`:

    ```rust
    pub enum LeftoverKind { Build, Stale, Incremental, Environment, Releases, Temp, Checkpoints, Images }
    pub struct SharedSpace { pub key: String, pub name: String, pub path: String, pub agents: Vec<Agent>, pub sessions: Vec<String>, pub last_activity: u64, pub active: bool, pub in_use: bool, pub skipped: Option<String>, pub items: Vec<LeftoverItem> }
    pub struct SessionSpace { pub id: String, pub agent: Agent, pub title: String, pub project: String, pub shared: Vec<String>, pub updated_at: u64, pub in_use: bool, pub record_bytes: u64, pub image_bytes: u64, pub images: u64, pub brain_bytes: u64, pub archivable: bool, pub items: Vec<LeftoverItem> }
    pub struct AgentTotal { pub agent: Agent, pub sessions: usize, pub bytes: u64, pub image_bytes: u64 }
    pub struct SpaceReport { pub shared: Vec<SharedSpace>, pub sessions: Vec<SessionSpace>, pub shared_total: u64, pub own_total: u64, pub agents: Vec<AgentTotal>, pub recommended: u64, pub disk_free: Option<u64>, pub scanned_at: u64, pub settings: Settings }
    pub struct Scan { pub report: SpaceReport, pub operations: HashMap<String, Operation> }
    ```

  - `LeftoverReport` and `ProjectLeftovers` are removed.
  - `Env` gains `pub protection: Protection`.
  - Constants `IN_USE_SECONDS: u64 = 3600`, `BLOCK_SESSION_IN_USE = "会话正在进行"`, `BLOCK_PROJECT_IN_USE = "有会话正在使用这个项目"`.

The session cards are filled in Task 5. In this task `sessions` stays empty, but `SharedSpace.sessions` already lists the linked session ids.

- [ ] **Step 1: Change the model**

In `model.rs`:
- add `Releases` to `LeftoverKind` after `Environment`, with the doc comment `/// Older release folders beyond the newest three.`;
- add `#[derive(Clone, Debug, Serialize)] #[serde(rename_all = "camelCase")]` structs exactly as in Interfaces;
- replace `LeftoverReport`/`ProjectLeftovers` with them;
- change `Scan.report` to `SpaceReport`.

Keep `LeftoverItem` and `Operation` unchanged.

- [ ] **Step 2: Write the failing tests**

In `tests.rs`, add the helpers below and change `machine()` so `Env` has `brain` (Task 3) and `protection: Protection::default()`. Replace the old `kinds(scan, key)` helper body with `shared(scan, key).items.iter().map(|i| (i.kind, i.recommended)).collect()`. Every existing test that read `scan.report.projects` now goes through `shared(..)`.

```rust
fn shared<'a>(scan: &'a super::model::Scan, key: &str) -> &'a super::model::SharedSpace {
    scan.report.shared.iter().find(|p| p.key == norm(Path::new(key))).expect("shared card")
}

#[test]
fn a_project_used_by_two_sessions_is_one_card_naming_both() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let a = work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY);
    let b = work(Agent::Codex, "codex:b", &project, NOW - 30 * DAY);
    let scan = scan_with(&[a, b], &Settings::default(), &m.env);
    let card = shared(&scan, &project.to_string_lossy());
    assert_eq!(card.sessions, vec!["claude:a".to_string(), "codex:b".to_string()]);
    assert_eq!(scan.report.shared.len(), 1);
    assert_eq!(scan.report.shared_total, card.items.iter().filter(|i| !matches!(i.kind, LeftoverKind::Stale | LeftoverKind::Incremental)).map(|i| i.bytes).sum::<u64>());
}

#[test]
fn a_session_at_work_blocks_its_projects_items() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let busy = work(Agent::Claude, "claude:busy", &project, NOW - 60);
    let scan = scan_with(&[busy], &Settings::default(), &m.env);
    let card = shared(&scan, &project.to_string_lossy());
    assert!(card.in_use);
    assert!(card.items.iter().all(|i| i.blocked.as_deref() == Some(super::scan::BLOCK_PROJECT_IN_USE) && !i.recommended));
}

#[test]
fn a_protected_build_folder_is_listed_locked() {
    let mut m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    m.env.protection = crate::space_analysis::protection::Protection::from_list(&crate::space_analysis::protection::ProtectionList {
        rules: vec![crate::space_analysis::protection::Rule {
            kind: crate::space_analysis::protection::RuleKind::Path,
            value: project.join("target").to_string_lossy().into_owned(),
            note: None,
            added_at: 0,
        }],
    });
    let scan = scan_with(&[work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY)], &Settings::default(), &m.env);
    let target = shared(&scan, &project.to_string_lossy()).items.iter().find(|i| i.kind == LeftoverKind::Build).unwrap();
    assert_eq!(target.blocked.as_deref(), Some(crate::space_analysis::protection::REASON_PROTECTED));
    assert!(!target.recommended);
}

#[test]
fn only_releases_older_than_the_newest_three_are_offered_and_never_ticked() {
    let m = machine();
    let project = m.root.join("projects").join("shipper");
    write(&project.join("package.json"), 10, NOW - 20 * DAY);
    for v in ["v0.1.0", "v0.2.0", "v0.3.0", "v0.4.0", "v0.5.0"] {
        write(&project.join("release").join(v).join("setup.exe"), 2 * MB, NOW - 20 * DAY);
    }
    let scan = scan_with(&[work(Agent::Codex, "codex:s", &project, NOW - 20 * DAY)], &Settings::default(), &m.env);
    let releases: Vec<&str> = shared(&scan, &project.to_string_lossy()).items.iter()
        .filter(|i| i.kind == LeftoverKind::Releases)
        .map(|i| i.path.rsplit(['\\', '/']).next().unwrap())
        .collect();
    let mut sorted = releases.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["v0.1.0", "v0.2.0"]);
    assert!(shared(&scan, &project.to_string_lossy()).items.iter().filter(|i| i.kind == LeftoverKind::Releases).all(|i| !i.recommended));
}
```

(Check that `Rule`'s field names in `space_analysis/protection.rs` are `kind, value, note, added_at`. They are, per the protection task.)

- [ ] **Step 3: Run the tests to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: FAIL to compile.

- [ ] **Step 4: Implement in `scan.rs`**

1. Constants and `Env`:

```rust
pub const IN_USE_SECONDS: u64 = 3600;
pub const BLOCK_SESSION_IN_USE: &str = "会话正在进行";
pub const BLOCK_PROJECT_IN_USE: &str = "有会话正在使用这个项目";
```

Add `pub protection: crate::space_analysis::protection::Protection,` to `Env`. `Env::system` must now return `Result<Env, String>` and set `protection: crate::space_analysis::protection::current()?`, because an unreadable list stops the scan. Update the caller in `run()` to `Env::system(&roots)?`.

2. `Builder` gains `protection: &'a Protection` and `block: Option<&'static str>`. In `push`, compute `blocked` in this order:
   1. `self.block` (in-use);
   2. `REASON_PROTECTED` if any `operation.paths` is protected;
   3. the existing running-program check.

```rust
let blocked = self
    .block
    .map(str::to_string)
    .or_else(|| {
        operation
            .paths
            .iter()
            .any(|p| self.protection.is_protected(p))
            .then(|| crate::space_analysis::protection::REASON_PROTECTED.to_string())
    })
    .or_else(|| /* existing running-program find_map, unchanged */);
```

3. Replace `groups(sessions)` with grouping by linked project roots:

```rust
struct Group<'a> {
    key: String,
    name: String,
    path: PathBuf,
    sessions: Vec<&'a Session>,
}

fn groups<'a>(sessions: &'a [Session], links: &[(String, Vec<PathBuf>)]) -> Vec<Group<'a>> {
    let by_id: HashMap<&str, &Session> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut by_key: HashMap<String, Group> = HashMap::new();
    for (id, roots) in links {
        let Some(session) = by_id.get(id.as_str()) else { continue };
        for root in roots {
            let key = norm(root);
            by_key
                .entry(key.clone())
                .or_insert_with(|| Group {
                    name: root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| key.clone()),
                    key,
                    path: root.clone(),
                    sessions: Vec::new(),
                })
                .sessions
                .push(session);
        }
    }
    let mut list: Vec<Group> = by_key.into_values().collect();
    for g in &mut list {
        g.sessions.sort_by(|a, b| a.id.cmp(&b.id));
    }
    list
}
```

In `scan_with`:
- first call `let links = super::links::link(sessions, env);` and `let groups = groups(sessions, &links);`;
- delete the Claude-only per-project temp/checkpoint/images blocks (moved to sessions in Task 5);
- keep the orphan-temp block;
- per group, compute `in_use = group.sessions.iter().any(|s| s.updated_at + IN_USE_SECONDS >= env.now)` and pass `block: in_use.then_some(BLOCK_PROJECT_IN_USE)` to the builder.

4. Releases. Stop filtering them out (`!matches!(item.kind, JunkKind::Releases)` goes away), then keep only those beyond the newest three. `project_junk` already omits the newest one:

```rust
let mut releases: Vec<&project_junk::JunkItem> = junk_items.iter().filter(|i| matches!(i.kind, JunkKind::Releases)).collect();
releases.sort_by_key(|i| std::cmp::Reverse(project_junk::version_of(i.id.rsplit('/').next().unwrap_or(&i.id)).unwrap_or_default()));
let kept_extra: std::collections::HashSet<&str> = releases.iter().take(2).map(|i| i.id.as_str()).collect();
```

In the item loop:
- skip `Releases` items whose id is in `kept_extra`;
- push the rest with `LeftoverKind::Releases`, `recommended = false`, label `format!("旧发布版本 {}", name)`, explain `"更早的发布版本，保留最新 3 个。需要时重新构建即可。"`.

5. Push `SharedSpace` instead of `ProjectLeftovers`:

```rust
shared.push(SharedSpace {
    key: group.key.clone(),
    name: group.name.clone(),
    path: group.path.to_string_lossy().into_owned(),
    agents, // same fold as before
    sessions: group.sessions.iter().map(|s| s.id.clone()).collect(),
    last_activity,
    active,
    in_use,
    skipped: skip.map(str::to_string),
    items,
});
```

The orphan block becomes a `SharedSpace` with `sessions: vec![]`, `in_use: false`.

6. Totals at the end:

```rust
let counted = |i: &&LeftoverItem| !matches!(i.kind, LeftoverKind::Stale | LeftoverKind::Incremental);
let shared_total = shared.iter().flat_map(|p| p.items.iter()).filter(counted).map(|i| i.bytes).sum();
let recommended = shared.iter().flat_map(|p| p.items.iter()).filter(|i| i.recommended).map(|i| i.bytes).sum();
```

Set the report fields:
- `sessions: Vec::new()`, `own_total: 0` and `agents: Vec::new()` (all three are filled in Task 5);
- `disk_free: crate::space_analysis::low_space::space_of(&claude_drive).map(|(_, free)| free)`, where `claude_drive` is the first 3 characters of `env.file_history` (for example `C:\`). If that function is private, make it `pub`;
- `scanned_at: env.now`, `settings: settings.clone()`.

7. Update `clean.rs::find` and `auto.rs` so they compile, iterating `scan.report.shared.iter().flat_map(|p| p.items.iter()).chain(scan.report.sessions.iter().flat_map(|s| s.items.iter()))`.

- [ ] **Step 5: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: PASS.

Existing tests that asserted per-project temp, checkpoints or images move in Task 5. Mark them `#[ignore = "moves to session cards in task 5"]` now, and remove the attribute in Task 5.

- [ ] **Step 6: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): shared space cards — one per project, naming every session that uses it

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 5: Space report — session cards

**Files:**
- Create: `src-tauri/src/sessions/leftovers/image_cache.rs`
- Modify: `src-tauri/src/sessions/leftovers/scan.rs` (fill `sessions`, `own_total`, `agents`)
- Modify: `src-tauri/src/sessions/leftovers/tests.rs`

**Interfaces:**
- Consumes: `slim::measure`, `links::link` output (already computed in `scan_with`).
- Produces:
  - `image_cache::images_in(path: &Path) -> slim::Saving`: cached on disk at `<data_dir>/stacker/space-images.json`, keyed by path, length and mtime;
  - `SessionSpace` rows for every Claude, Codex and Antigravity top-level session (`client != Automation`).

- [ ] **Step 1: Write the failing tests**

Append to `tests.rs`:

```rust
fn session_card<'a>(scan: &'a super::model::Scan, id: &str) -> &'a super::model::SessionSpace {
    scan.report.sessions.iter().find(|s| s.id == id).expect("session card")
}

#[test]
fn a_claude_session_owns_its_record_temp_and_checkpoints() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 40 * DAY);
    let transcript = m.root.join("claude").join("projects").join("p").join("aaaaaaaa-0000-0000-0000-000000000001.jsonl");
    write(&transcript, 3 * MB, NOW - 40 * DAY);
    let mut s = work(Agent::Claude, "claude:aaaaaaaa-0000-0000-0000-000000000001", &project, NOW - 40 * DAY);
    s.native_id = "aaaaaaaa-0000-0000-0000-000000000001".into();
    s.path = transcript.to_string_lossy().into_owned();
    s.bytes = 3 * MB as u64;
    write(&m.env.temp_claude.join("p").join(&s.native_id).join("x.bin"), 2 * MB, NOW - 40 * DAY);
    write(&m.env.file_history.join(&s.native_id).join("snap"), 2 * MB, NOW - 40 * DAY);
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    let card = session_card(&scan, "claude:aaaaaaaa-0000-0000-0000-000000000001");
    assert_eq!(card.record_bytes, 3 * MB as u64);
    let kinds: Vec<LeftoverKind> = card.items.iter().map(|i| i.kind).collect();
    assert!(kinds.contains(&LeftoverKind::Temp) && kinds.contains(&LeftoverKind::Checkpoints));
    assert_eq!(card.shared, vec![norm(&project)]);
    assert!(card.archivable);
}

#[test]
fn an_antigravity_session_is_shown_but_offers_nothing_to_clean() {
    let m = machine();
    let db = m.root.join("antigravity").join("conversations").join("g1.db");
    write(&db, 2 * MB, NOW - 40 * DAY);
    write(&m.env.brain.join("g1").join("scratch").join("a.txt"), 2 * MB, NOW - 40 * DAY);
    let mut s = work(Agent::Antigravity, "antigravity:g1", &m.root.join("nowhere"), NOW - 40 * DAY);
    s.native_id = "g1".into();
    s.path = db.to_string_lossy().into_owned();
    s.bytes = 2 * MB as u64;
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    let card = session_card(&scan, "antigravity:g1");
    assert!(card.items.is_empty() && !card.archivable);
    assert_eq!(card.brain_bytes, 2 * MB as u64);
}

#[test]
fn own_total_counts_records_and_brains_once() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 40 * DAY);
    let mut a = work(Agent::Codex, "codex:a", &project, NOW - 40 * DAY);
    a.bytes = 5;
    let mut b = work(Agent::Codex, "codex:b", &project, NOW - 40 * DAY);
    b.bytes = 7;
    let scan = scan_with(&[a, b], &Settings::default(), &m.env);
    assert_eq!(scan.report.own_total, 12);
    let codex = scan.report.agents.iter().find(|t| t.agent == Agent::Codex).unwrap();
    assert_eq!((codex.sessions, codex.bytes), (2, 12));
}

#[test]
fn a_session_at_work_cannot_be_cleaned() {
    let m = machine();
    let project = rust_project(&m.root, NOW);
    let transcript = m.root.join("codex").join("r.jsonl");
    write(&transcript, 10, NOW);
    let mut s = work(Agent::Codex, "codex:now", &project, NOW - 30);
    s.path = transcript.to_string_lossy().into_owned();
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    let card = session_card(&scan, "codex:now");
    assert!(card.in_use && !card.archivable);
}
```

Remove the `#[ignore]` attributes added in Task 4. Rewrite each of those tests to read `session_card(..)` instead of a project's items; the assertions about kinds and ticks stay the same.

- [ ] **Step 2: Run the tests to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: FAIL (`session_card` finds nothing).

- [ ] **Step 3: Implement the image cache**

Create `image_cache.rs`:

```rust
//! Screenshot counts per transcript, kept on disk: counting means reading every transcript
//! (gigabytes), and most of them never change again.

use super::slim::{self, Saving};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Entry {
    len: u64,
    modified: u64,
    bytes: u64,
    images: u64,
}

static CACHE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

fn file() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("stacker-test-space-images.json");
    }
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("stacker").join("space-images.json")
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some((meta.len(), modified))
}

/// What `slim::measure` says about the transcript, from the cache when it has not changed.
pub fn images_in(path: &Path) -> Saving {
    let Some((len, modified)) = stamp(path) else { return Saving::default() };
    let key = path.to_string_lossy().to_lowercase();
    let mut guard = match CACHE.lock() { Ok(g) => g, Err(_) => return slim::measure(path).unwrap_or_default() };
    let map = guard.get_or_insert_with(|| {
        std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    });
    if let Some(e) = map.get(&key).filter(|e| e.len == len && e.modified == modified) {
        return Saving { bytes: e.bytes, images: e.images };
    }
    drop(guard);
    let found = slim::measure(path).unwrap_or_default();
    if let Ok(mut guard) = CACHE.lock() {
        guard.get_or_insert_with(HashMap::new).insert(key, Entry { len, modified, bytes: found.bytes, images: found.images });
    }
    found
}

/// Writes the cache back, dropping transcripts that are gone.
pub fn save() {
    let Ok(mut guard) = CACHE.lock() else { return };
    let Some(map) = guard.as_mut() else { return };
    map.retain(|path, _| Path::new(path).exists());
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
```

Delete `scan.rs`'s old in-memory `images_in` and its static, and call `super::image_cache::images_in`. Call `super::image_cache::save()` at the end of `run()`, not in `scan_with`, so tests do not write it.

- [ ] **Step 4: Build session cards in `scan_with`**

After the shared cards, before the totals:

```rust
let linked: HashMap<&str, &Vec<PathBuf>> = links.iter().map(|(id, roots)| (id.as_str(), roots)).collect();
let mut cards = Vec::new();
for s in sessions.iter().filter(|s| {
    matches!(s.agent, Agent::Claude | Agent::Codex | Agent::Antigravity)
        && s.client != crate::sessions::model::ClientTag::Automation
}) {
    let in_use = s.updated_at + IN_USE_SECONDS >= env.now;
    let mut builder = Builder {
        key: s.id.clone(),
        items: Vec::new(),
        operations: &mut operations,
        running: &running,
        protection: &env.protection,
        block: in_use.then_some(BLOCK_SESSION_IN_USE),
    };
    let mut found = slim::Saving::default();
    let mut brain_bytes = 0;
    if s.agent == Agent::Antigravity {
        brain_bytes = project_junk::size_of(&env.brain.join(&s.native_id)).0;
    } else {
        let transcripts: Vec<PathBuf> = std::iter::once(&s.path).chain(&s.copies).map(PathBuf::from).collect();
        for t in &transcripts {
            let f = super::image_cache::images_in(t);
            found.bytes += f.bytes;
            found.images += f.images;
        }
        builder.push(
            LeftoverKind::Images,
            "images",
            format!("压缩 {} 张截图", found.images),
            "把截图缩小到模型实际接收的尺寸，格式不变、文字全留，照样能查看和续聊。",
            format!("{} 张截图", found.images),
            (found.bytes, found.images),
            settings.slim && s.updated_at < slim_after,
            Operation { root: common_root(&transcripts), paths: transcripts.clone(), slim: true },
        );
    }
    if s.agent == Agent::Claude {
        let folders = temp.remove(&s.native_id.to_lowercase()).unwrap_or_default();
        let (bytes, files) = folders.iter().map(|f| project_junk::size_of(f)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        builder.push(
            LeftoverKind::Temp, "temp", "会话临时目录".into(),
            "Claude 为会话准备的草稿目录，会话结束后就用不上了。",
            folders.first().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
            (bytes, files), s.updated_at < inactive_after,
            Operation { root: env.temp_claude.clone(), paths: folders, slim: false },
        );
        let history = env.file_history.join(&s.native_id);
        if history.is_dir() {
            let (bytes, files, _) = project_junk::size_of(&history);
            builder.push(
                LeftoverKind::Checkpoints, "checkpoints", "检查点".into(),
                "用于回退文件改动的快照；删除后这个会话不能再回退，但仍可查看和续聊。",
                history.to_string_lossy().into_owned(), (bytes, files), s.updated_at < checkpoints_after,
                Operation { root: env.file_history.clone(), paths: vec![history], slim: false },
            );
        }
    }
    let shared_keys: Vec<String> = linked.get(s.id.as_str()).map(|r| r.iter().map(|p| norm(p)).collect()).unwrap_or_default();
    let project = linked.get(s.id.as_str()).and_then(|r| r.first())
        .and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut items = builder.items;
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    cards.push(SessionSpace {
        id: s.id.clone(),
        agent: s.agent,
        title: s.title.clone(),
        project,
        shared: shared_keys,
        updated_at: s.updated_at,
        in_use,
        record_bytes: s.bytes,
        image_bytes: found.bytes,
        images: found.images,
        brain_bytes,
        archivable: !in_use && matches!(s.agent, Agent::Claude | Agent::Codex),
        items,
    });
}
cards.sort_by_key(|c| std::cmp::Reverse(c.record_bytes + c.brain_bytes));
```

Remember:
- `Builder::push` drops items under 1 MB or without paths, so empty temp folders disappear on their own;
- in the orphan-temp block, the `temp` map now holds only what no session card took.

Totals:

```rust
let own_total = cards.iter().map(|c| c.record_bytes + c.brain_bytes).sum();
let mut agents: Vec<AgentTotal> = Vec::new();
for c in &cards {
    match agents.iter_mut().find(|t| t.agent == c.agent) {
        Some(t) => { t.sessions += 1; t.bytes += c.record_bytes + c.brain_bytes; t.image_bytes += c.image_bytes; }
        None => agents.push(AgentTotal { agent: c.agent, sessions: 1, bytes: c.record_bytes + c.brain_bytes, image_bytes: c.image_bytes }),
    }
}
```

`recommended` adds the session items' recommended bytes too.

- [ ] **Step 5: Run the tests and clippy**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml clippy --all-targets -- -D warnings`
Expected: PASS, no warnings. If clippy flags `too_many_arguments` on `push`, keep the existing `#[allow]`.

- [ ] **Step 6: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/sessions/leftovers
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): session cards — each session's own record, screenshots, temp and checkpoints

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 6: Cleaning re-checks protection; the daily run uses the new report

**Files:**
- Modify: `src-tauri/src/sessions/leftovers/clean.rs`
- Modify: `src-tauri/src/sessions/leftovers/auto.rs`
- Modify: `src-tauri/src/sessions/leftovers/tests.rs`

**Interfaces:**
- Consumes: `Scan` (Task 4/5), `crate::space_analysis::protection::{current, Protection, REASON_PROTECTED}`.
- Produces:
  - `clean::run_items_with(items, protection: &Protection, publish)`; `run_items(items, publish)` loads `current()` and refuses everything if that fails;
  - `CleanupItemResult.detail = REASON_PROTECTED` for a protected path.

- [ ] **Step 1: Write the failing test**

Append to `tests.rs`:

```rust
#[test]
fn an_item_protected_after_the_preview_is_not_deleted() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let scan = scan_with(&[work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY)], &Settings::default(), &m.env);
    let item = shared(&scan, &project.to_string_lossy()).items.iter().find(|i| i.kind == LeftoverKind::Build).unwrap().clone();
    let op = scan.operations.get(&item.id).unwrap().clone();
    let target = op.paths[0].clone();
    let protection = crate::space_analysis::protection::Protection::from_list(&crate::space_analysis::protection::ProtectionList {
        rules: vec![crate::space_analysis::protection::Rule {
            kind: crate::space_analysis::protection::RuleKind::Path,
            value: target.to_string_lossy().into_owned(),
            note: None,
            added_at: 0,
        }],
    });
    let job = super::clean::run_items_with(vec![(item, op)], &protection, &|_| {});
    assert!(target.exists());
    assert_eq!(job.items[0].status, "failed");
    assert_eq!(job.items[0].detail, crate::space_analysis::protection::REASON_PROTECTED);
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib an_item_protected_after_the_preview`
Expected: FAIL to compile (`run_items_with`).

- [ ] **Step 3: Implement**

In `clean.rs`:

```rust
use crate::space_analysis::protection::{Protection, REASON_PROTECTED};

/// Runs the cleaning, re-reading the protection list first; an unreadable list cleans nothing.
pub fn run_items(items: Vec<(LeftoverItem, Operation)>, publish: &dyn Fn(&CleanupJob)) -> CleanupJob {
    match crate::space_analysis::protection::current() {
        Ok(protection) => run_items_with(items, &protection, publish),
        Err(_) => {
            let state = CleanupJob { state: "failed".into(), total: items.len(), error: "E_PROTECTION_DAMAGED".into(), ..Default::default() };
            publish(&state);
            state
        }
    }
}
```

Rename the old `run_items` body to `pub fn run_items_with(items, protection: &Protection, publish)`. At the top of the per-item loop:

```rust
if operation.paths.iter().any(|p| protection.is_protected(p)) {
    state.items.push(CleanupItemResult {
        id: item.id.clone(),
        label: item.label.clone(),
        status: "failed".into(),
        detail: REASON_PROTECTED.into(),
        freed: 0,
    });
    state.done += 1;
    publish(&state);
    continue;
}
```

`verify` already returns `E_APP_RUNNING` for blocked items. Make it also map a `REASON_PROTECTED` or in-use block to `E_CHANGED`, so a preview taken before the lock fails cleanly:

```rust
if let Some(reason) = item.blocked.as_deref() {
    return Err(if reason.starts_with("有程序正在运行") { "E_APP_RUNNING" } else { "E_CHANGED" }.into());
}
```

`find` iterates shared and session items (done in Task 4).

In `auto.rs`, collect items from both lists:

```rust
let items: Vec<_> = scan.report.shared.iter().flat_map(|p| p.items.iter())
    .chain(scan.report.sessions.iter().flat_map(|s| s.items.iter()))
    .filter(|item| item.recommended && item.blocked.is_none())
    .filter_map(|item| Some((item.clone(), scan.operations.get(&item.id)?.clone())))
    .collect();
```

- [ ] **Step 4: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/sessions/leftovers
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): session space cleaning honours the protection list

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 7: AI review — keep-only verdicts

**Files:**
- Create: `src-tauri/src/sessions/leftovers/ai.rs`
- Modify: `src-tauri/src/sessions/leftovers/mod.rs` (module + command)
- Modify: `src-tauri/src/lib.rs` (register `leftovers_ai_review`)

**Interfaces:**
- Consumes: `scan::cached(false)`, `crate::ai_config::complete(prompt: &str) -> Result<String, String>`.
- Produces:
  - `#[derive(Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct AiVerdict { pub id: String, pub keep: bool, pub note: String }`;
  - `ai::parse_review(text: &str, asked: &[String]) -> Result<Vec<AiVerdict>, String>`;
  - command `leftovers_ai_review(ids: Vec<String>) -> Result<Vec<AiVerdict>, String>`.

- [ ] **Step 1: Write the failing tests**

Create `ai.rs`:

```rust
//! Asks the configured model about items the rules list. It sees names and sizes only, and
//! its answer can only hold an item back or explain it: whether something may be deleted is
//! the rules' call.

use super::model::{LeftoverItem, Scan};
use serde::{Deserialize, Serialize};

const MAX_ITEMS: usize = 40;
const MAX_NAMES: usize = 50;
const MAX_NOTE: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiVerdict {
    pub id: String,
    pub keep: bool,
    pub note: String,
}

impl Default for AiVerdict {
    fn default() -> Self {
        Self { id: String::new(), keep: false, note: String::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_ids_and_empty_answers_are_dropped_and_notes_are_cut() {
        let asked = vec!["a".to_string(), "b".to_string()];
        let reply = format!(
            "好的：```json\n[{{\"id\":\"a\",\"keep\":true,\"note\":\"{}\"}},{{\"id\":\"zzz\",\"keep\":true,\"note\":\"x\"}},{{\"id\":\"b\",\"keep\":false,\"note\":\"\"}}]\n```",
            "很".repeat(100)
        );
        let verdicts = parse_review(&reply, &asked).unwrap();
        assert_eq!(verdicts.len(), 1);
        assert_eq!(verdicts[0].id, "a");
        assert!(verdicts[0].keep);
        assert_eq!(verdicts[0].note.chars().count(), MAX_NOTE);
    }

    #[test]
    fn a_reply_without_a_list_is_an_error() {
        assert_eq!(parse_review("看不出来", &["a".into()]).unwrap_err(), "E_AI_REPLY");
    }

    #[test]
    fn the_prompt_carries_names_and_sizes_but_no_contents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("rel").join("v1")).unwrap();
        std::fs::write(dir.path().join("rel").join("secret.txt"), "TOP-SECRET").unwrap();
        let item = LeftoverItem {
            id: "k|Releases|rel".into(),
            kind: super::super::model::LeftoverKind::Releases,
            label: "旧发布版本 rel".into(),
            explain: String::new(),
            path: dir.path().join("rel").to_string_lossy().into_owned(),
            bytes: 5 << 20,
            files: 2,
            recommended: false,
            blocked: None,
        };
        let text = prompt(&[(&item, vec![dir.path().join("rel")], "datluma".into(), vec!["重构方案".into()])]);
        assert!(text.contains("secret.txt") && text.contains("v1") && text.contains("datluma"));
        assert!(!text.contains("TOP-SECRET"));
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers::ai`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

Add above the tests:

```rust
fn first_names(paths: &[std::path::PathBuf]) -> Vec<String> {
    let mut names = Vec::new();
    for path in paths {
        if let Ok(entries) = std::fs::read_dir(path) {
            names.extend(entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
        }
        if names.len() >= MAX_NAMES {
            break;
        }
    }
    names.truncate(MAX_NAMES);
    names
}

type Asked<'a> = (&'a LeftoverItem, Vec<std::path::PathBuf>, String, Vec<String>);

pub fn prompt(items: &[Asked]) -> String {
    let rows: Vec<serde_json::Value> = items
        .iter()
        .map(|(item, paths, project, titles)| {
            serde_json::json!({
                "id": item.id,
                "rule": item.label,
                "path": item.path,
                "sizeMB": item.bytes / (1 << 20),
                "project": project,
                "sessions": titles,
                "names": first_names(paths),
            })
        })
        .collect();
    format!(
        "你是 Windows 开发机的磁盘空间顾问。下面是规则判断为可清理的项目（JSON），清理规则已经确认它们能重新生成。\n\
         请只指出其中**不建议删除**的项（比如看起来是唯一的发布包、手工放进去的文件），并给一句理由；\
         看不出问题的项不要输出。也可以对规则认不出的目录给一句说明（keep 为 false）。\n\
         只输出一个 JSON 数组，不要其他文字：[{{\"id\":\"…\",\"keep\":true,\"note\":\"不超过 30 字\"}}]。\n\n{}",
        serde_json::to_string_pretty(&rows).unwrap_or_default()
    )
}

fn first_array(text: &str) -> Option<&str> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    (end > start).then(|| &text[start..=end])
}

pub fn parse_review(text: &str, asked: &[String]) -> Result<Vec<AiVerdict>, String> {
    let array = first_array(text).ok_or("E_AI_REPLY")?;
    let list: Vec<AiVerdict> = serde_json::from_str(array).map_err(|_| "E_AI_REPLY")?;
    Ok(list
        .into_iter()
        .filter(|v| asked.contains(&v.id))
        .filter(|v| v.keep || !v.note.trim().is_empty())
        .map(|mut v| {
            v.note = v.note.trim().chars().take(MAX_NOTE).collect();
            v
        })
        .collect())
}

/// The ids, looked up in the last scan; the largest first, at most forty.
pub fn review(scan: &Scan, ids: &[String]) -> Result<Vec<AiVerdict>, String> {
    let titles = |keys: &[String]| -> Vec<String> {
        scan.report.sessions.iter().filter(|s| s.shared.iter().any(|k| keys.contains(k))).take(3).map(|s| s.title.clone()).collect()
    };
    let mut asked: Vec<Asked> = Vec::new();
    for shared in &scan.report.shared {
        for item in shared.items.iter().filter(|i| ids.contains(&i.id)) {
            let paths = scan.operations.get(&item.id).map(|o| o.paths.clone()).unwrap_or_default();
            asked.push((item, paths, shared.name.clone(), titles(std::slice::from_ref(&shared.key))));
        }
    }
    asked.sort_by_key(|a| std::cmp::Reverse(a.0.bytes));
    asked.truncate(MAX_ITEMS);
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let asked_ids: Vec<String> = asked.iter().map(|a| a.0.id.clone()).collect();
    let reply = crate::ai_config::complete(&prompt(&asked))?;
    parse_review(&reply, &asked_ids)
}
```

Only shared items go to the model; a session's own items are records and screenshots, whose verdict is not a judgement call.

In `mod.rs`, add `pub mod ai;` and:

```rust
#[tauri::command]
pub async fn leftovers_ai_review(ids: Vec<String>) -> Result<Vec<ai::AiVerdict>, String> {
    crate::sessions::commands::blocking(move || ai::review(&scan::cached(false)?, &ids)).await
}
```

Register `sessions::leftovers::leftovers_ai_review` in `lib.rs` next to `leftovers_scan`.

- [ ] **Step 4: Run the tests**

Run: `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib leftovers`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): AI review of space items that can only hold an item back

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 8: Frontend types, calls and pure helpers

**Files:**
- Modify: `src/features/sessions/types.ts:280-285`
- Modify: `src/features/sessions/api.ts` (`scanLeftovers` return type; add `reviewSpace`)
- Create: `src/features/sessions/spaceView.ts`
- Create: `src/features/sessions/spaceView.test.ts`

**Interfaces:**
- Produces (TS):

```ts
export type LeftoverKind = "build" | "stale" | "incremental" | "environment" | "releases" | "temp" | "checkpoints" | "images";
export type SharedSpace = { key: string; name: string; path: string; agents: AgentName[]; sessions: string[]; lastActivity: number; active: boolean; inUse: boolean; skipped: string | null; items: LeftoverItem[] };
export type SessionSpace = { id: string; agent: AgentName; title: string; project: string; shared: string[]; updatedAt: number; inUse: boolean; recordBytes: number; imageBytes: number; images: number; brainBytes: number; archivable: boolean; items: LeftoverItem[] };
export type AgentTotal = { agent: AgentName; sessions: number; bytes: number; imageBytes: number };
export type SpaceReport = { shared: SharedSpace[]; sessions: SessionSpace[]; sharedTotal: number; ownTotal: number; agents: AgentTotal[]; recommended: number; diskFree: number | null; scannedAt: number; settings: LeftoverSettings };
export type AiVerdict = { id: string; keep: boolean; note: string };
```

- `spaceView.ts` exports:
  - `related(report, key): Set<string>`: the card itself plus the cards linked to it, as `shared:<key>` / `session:<id>`;
  - `cardTicks(items, verdicts): string[]`: the item ids a card's checkbox selects;
  - `selectedBytes(report, ids: Set<string>): number`: each item once; a stale or incremental part is not counted when its parent build is selected.

- [ ] **Step 1: Update the types and API**

In `types.ts`, replace lines 280–285 (the leftover types) with the block above. Keep `LeftoverItem`, `LeftoverSettings` and `LeftoverPreview` unchanged, and delete `ProjectLeftovers` and `LeftoverReport`.

In `api.ts`:
- change the import of `LeftoverReport` to `SpaceReport, AiVerdict`;
- change `scanLeftovers` to `invoke<SpaceReport>`;
- add:

```ts
export const reviewSpace = (ids: string[]) => invoke<AiVerdict[]>("leftovers_ai_review", { ids });
```

- [ ] **Step 2: Write the failing tests**

Create `spaceView.test.ts`:

```ts
import { describe, expect, it } from "vitest";
import { cardTicks, related, selectedBytes } from "./spaceView";
import type { LeftoverItem, SpaceReport } from "./types";

const item = (id: string, kind: LeftoverItem["kind"], bytes: number, recommended = true, blocked: string | null = null): LeftoverItem =>
  ({ id, kind, label: id, explain: "", path: id, bytes, files: 1, recommended, blocked });

const report = {
  shared: [
    { key: "p", name: "p", path: "p", agents: ["claude"], sessions: ["s1", "s2"], lastActivity: 0, active: false, inUse: false, skipped: null,
      items: [item("p|Build|target", "build", 100), item("p|Stale|target:stale", "stale", 30), item("p|Releases|r", "releases", 10, false)] },
    { key: "q", name: "q", path: "q", agents: ["codex"], sessions: ["s3"], lastActivity: 0, active: false, inUse: false, skipped: null, items: [] },
  ],
  sessions: [
    { id: "s1", agent: "claude", title: "", project: "p", shared: ["p"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 2, images: 1, brainBytes: 0, archivable: true, items: [item("s1|Images|images", "images", 2)] },
    { id: "s2", agent: "codex", title: "", project: "p", shared: ["p"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 0, images: 0, brainBytes: 0, archivable: true, items: [] },
    { id: "s3", agent: "codex", title: "", project: "q", shared: ["q"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 0, images: 0, brainBytes: 0, archivable: true, items: [] },
  ],
} as unknown as SpaceReport;

describe("related", () => {
  it("a session lights up the projects it used", () => {
    expect([...related(report, "session:s1")].sort()).toEqual(["session:s1", "shared:p"]);
  });
  it("a project lights up every session that used it", () => {
    expect([...related(report, "shared:p")].sort()).toEqual(["session:s1", "session:s2", "shared:p"]);
  });
});

describe("cardTicks", () => {
  it("takes recommended unblocked items and leaves releases and AI-kept ones", () => {
    const items = [item("a", "build", 1), item("b", "releases", 1, false), item("c", "build", 1, true, "会话正在进行"), item("d", "build", 1)];
    expect(cardTicks(items, [{ id: "d", keep: true, note: "唯一的发布包" }])).toEqual(["a"]);
  });
});

describe("selectedBytes", () => {
  it("counts a build once and not its stale part", () => {
    expect(selectedBytes(report, new Set(["p|Build|target", "p|Stale|target:stale", "s1|Images|images"]))).toBe(102);
  });
  it("counts a stale part on its own when the build is not ticked", () => {
    expect(selectedBytes(report, new Set(["p|Stale|target:stale"]))).toBe(30);
  });
});
```

- [ ] **Step 3: Run them to see them fail**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npx vitest run src/features/sessions/spaceView.test.ts`
Expected: FAIL (module not found).

- [ ] **Step 4: Implement**

Create `spaceView.ts`:

```ts
import type { AiVerdict, LeftoverItem, SpaceReport } from "./types";

/** The card and every card linked to it: a session's projects, or a project's sessions. */
export function related(report: SpaceReport, key: string): Set<string> {
  const out = new Set([key]);
  if (key.startsWith("session:")) {
    const s = report.sessions.find((x) => `session:${x.id}` === key);
    s?.shared.forEach((k) => out.add(`shared:${k}`));
  } else {
    const p = report.shared.find((x) => `shared:${x.key}` === key);
    p?.sessions.forEach((id) => out.add(`session:${id}`));
  }
  return out;
}

/** What a card's own checkbox ticks: the rules' picks, minus anything locked or held back by AI. */
export function cardTicks(items: LeftoverItem[], verdicts: AiVerdict[]): string[] {
  const kept = new Set(verdicts.filter((v) => v.keep).map((v) => v.id));
  return items.filter((i) => i.recommended && !i.blocked && !kept.has(i.id)).map((i) => i.id);
}

/** The build folder a stale or incremental part belongs to (mirrors clean.rs `parent_of`). */
export function parentOf(id: string): string | null {
  const base = id.endsWith(":stale") ? id.slice(0, -6) : id.endsWith(":incremental") ? id.slice(0, -12) : null;
  return base && base.replace("|Stale|", "|Build|").replace("|Incremental|", "|Build|");
}

/** Bytes freed by the ticked items, each counted once. */
export function selectedBytes(report: SpaceReport, ids: Set<string>): number {
  const all = [...report.shared.flatMap((p) => p.items), ...report.sessions.flatMap((s) => s.items)];
  return all
    .filter((i) => ids.has(i.id))
    .filter((i) => { const parent = parentOf(i.id); return !parent || !ids.has(parent); })
    .reduce((n, i) => n + i.bytes, 0);
}
```

- [ ] **Step 5: Run tests and typecheck**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npx vitest run src/features/sessions/spaceView.test.ts && npm run typecheck`
Expected: tests PASS. Typecheck fails only in `LeftoversPanel.tsx` (it still reads the old report). Task 10 removes that panel, so ignore those errors for now.

- [ ] **Step 6: Commit**

```bash
git -C D:/Projects/rust/envswitch add src/features/sessions/types.ts src/features/sessions/api.ts src/features/sessions/spaceView.ts src/features/sessions/spaceView.test.ts
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): space report types and selection helpers

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 9: Space page components

**Files:**
- Create: `src/features/sessions/space/SpaceOverview.tsx`
- Create: `src/features/sessions/space/SharedCard.tsx`
- Create: `src/features/sessions/space/SessionCard.tsx`
- Create: `src/features/sessions/space/ItemSheet.tsx`
- Create: `src/features/sessions/space/SpaceSettings.tsx`
- Create: `src/features/sessions/SpacePanel.tsx`
- Create: `src/features/sessions/SpacePanel.test.tsx`
- Modify: `src/features/sessions/sessions.css` (append the space styles)

**Interfaces:**
- Consumes:
  - `scanLeftovers`, `reviewSpace`, `saveLeftoverSettings` (api.ts);
  - `related`, `cardTicks`, `selectedBytes` (spaceView.ts);
  - `LeftoversDialog` (unchanged props `{ ids, onClose }`);
  - `DeleteDialog` (`{ ids, onClose, note? }`, Task 10);
  - `formatSpaceBytes` from `../space-analysis/components/SpaceOverview`;
  - `Modal`, `useToast` from `../../ui`;
  - `useI18n` from `../../i18n`;
  - `errorMessage` from `./types`.
- Produces: `export function SpacePanel()`.

Agent marks: `claude` → `CC` (`.sp-av.cc`), `codex` → `CX` (`.sp-av.cx`), `antigravity` → `AG` (`.sp-av.ag`).

- [ ] **Step 1: Write the failing component test**

Create `SpacePanel.test.tsx`. Mirror how `FootprintPanel.test.tsx` mocks `../../invoke`; open it and copy its `vi.mock` and render helpers.

```tsx
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { SpacePanel } from "./SpacePanel";

const report = {
  shared: [{ key: "e:\\w\\datluma", name: "datluma", path: "E:\\w\\datluma", agents: ["claude", "antigravity"], sessions: ["claude:a", "antigravity:g"], lastActivity: 1_700_000_000, active: false, inUse: false, skipped: null,
    items: [{ id: "k|Build|target", kind: "build", label: "Rust 构建产物（target）", explain: "", path: "E:\\w\\datluma\\target", bytes: 40 * 2 ** 30, files: 1, recommended: true, blocked: null }] }],
  sessions: [
    { id: "claude:a", agent: "claude", title: "交接文档", project: "datluma", shared: ["e:\\w\\datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 790 * 2 ** 20, imageBytes: 10 * 2 ** 20, images: 205, brainBytes: 0, archivable: true, items: [] },
    { id: "antigravity:g", agent: "antigravity", title: "重构方案", project: "datluma", shared: ["e:\\w\\datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 3 * 2 ** 20, imageBytes: 0, images: 0, brainBytes: 2 ** 20, archivable: false, items: [] },
  ],
  sharedTotal: 40 * 2 ** 30, ownTotal: 794 * 2 ** 20, agents: [], recommended: 40 * 2 ** 30, diskFree: null, scannedAt: 1_700_000_000,
  settings: { inactiveDays: 7, checkpointDays: 30, slim: false, slimDays: 30, auto: false, autoLastRun: 0, autoLastFreed: 0, autoLastError: "" },
};

vi.mock("../../invoke", () => ({ invoke: vi.fn(async (cmd: string) => (cmd === "leftovers_scan" ? report : null)) }));

describe("SpacePanel", () => {
  it("shows a project card and the session cards that use it, and ticking adds up once", async () => {
    render(<SpacePanel />);
    await waitFor(() => expect(screen.getByText("datluma")).toBeTruthy());
    expect(screen.getByText("交接文档")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /datluma/ }));
    expect(screen.getByText(/已选 1 项/)).toBeTruthy();
  });

  it("clicking a session dims cards it does not use", async () => {
    render(<SpacePanel />);
    await waitFor(() => expect(screen.getByText("交接文档")).toBeTruthy());
    fireEvent.click(screen.getByText("交接文档"));
    // Its project stays lit; the other session on that project is not part of this one.
    expect(document.querySelectorAll(".sp-card.dim").length).toBe(1);
    expect(document.querySelector(".sp-card.on")).toBeTruthy();
  });
});
```

- [ ] **Step 2: Run it to see it fail**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npx vitest run src/features/sessions/SpacePanel.test.tsx`
Expected: FAIL (module not found).

- [ ] **Step 3: Implement the components**

`space/SpaceOverview.tsx`:

```tsx
import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { SpaceReport } from "../types";

const NAMES: Record<string, [string, string]> = { claude: ["Claude Code", "cc"], codex: ["Codex", "cx"], antigravity: ["Antigravity", "ag"] };

/** The ring of shared against own space, and what each agent holds. */
export function SpaceOverview({ report }: { report: SpaceReport }) {
  const { tr } = useI18n();
  const total = report.sharedTotal + report.ownTotal || 1;
  const circ = 2 * Math.PI * 48;
  const sharedLen = (report.sharedTotal / total) * circ;
  return <section className="sp-overview">
    <svg viewBox="0 0 120 120" width="112" height="112" aria-hidden="true">
      <circle cx="60" cy="60" r="48" className="sp-ring-bg" />
      <circle cx="60" cy="60" r="48" className="sp-ring-shared" strokeDasharray={`${sharedLen} ${circ}`} transform="rotate(-90 60 60)" />
      <circle cx="60" cy="60" r="48" className="sp-ring-own" strokeDasharray={`${circ - sharedLen} ${circ}`} strokeDashoffset={-sharedLen} transform="rotate(-90 60 60)" />
      <text x="60" y="64" textAnchor="middle" className="sp-ring-text">{bytes(report.sharedTotal + report.ownTotal)}</text>
    </svg>
    <div className="sp-overview-body">
      <div className="sp-overview-head">
        <b>{tr("智能体会话占用")}</b>
        <small>{report.diskFree != null && <>{tr("磁盘剩余")} {bytes(report.diskFree)} · </>}{tr("扫描于")} {new Date(report.scannedAt * 1000).toLocaleTimeString()}</small>
      </div>
      <div className="sp-legend">
        <span><i className="sp-dot shared" />{tr("共用空间")} {bytes(report.sharedTotal)}</span>
        <span><i className="sp-dot own" />{tr("会话自己")} {bytes(report.ownTotal)}</span>
      </div>
      <div className="sp-agents">
        {report.agents.map((a) => {
          const [name, cls] = NAMES[a.agent] ?? [a.agent, ""];
          const share = a.bytes ? Math.round((a.imageBytes / a.bytes) * 100) : 0;
          return <div key={a.agent}>
            <small><span className={`sp-av sm ${cls}`}>{cls.toUpperCase()}</span>{name}</small>
            <b>{bytes(a.bytes)}</b>
            <div className="sp-bar"><i className={cls} style={{ width: `${share}%` }} /></div>
            <small className="muted">{a.sessions} {tr("个会话")}{share >= 20 && <> · {tr("截图占")} {share}%</>}</small>
          </div>;
        })}
      </div>
    </div>
  </section>;
}
```

`space/SharedCard.tsx`:

```tsx
import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { AiVerdict, SharedSpace } from "../types";

const AV: Record<string, string> = { claude: "cc", codex: "cx", antigravity: "ag" };
const daysAgo = (t: number) => Math.max(0, Math.floor((Date.now() / 1000 - t) / 86400));

type Props = { card: SharedSpace; state: "" | "on" | "dim"; ticked: boolean; verdicts: AiVerdict[]; onFocus: () => void; onTick: () => void; onOpen: () => void };

export function SharedCard({ card, state, ticked, verdicts, onFocus, onTick, onOpen }: Props) {
  const { tr } = useI18n();
  const counted = card.items.filter((i) => i.kind !== "stale" && i.kind !== "incremental");
  const total = counted.reduce((n, i) => n + i.bytes, 0) || 1;
  const locked = card.inUse || counted.every((i) => !!i.blocked);
  const note = verdicts.find((v) => card.items.some((i) => i.id === v.id));
  const releases = card.items.some((i) => i.kind === "releases");
  return <article className={`sp-card ${state} ${ticked ? "sel" : ""}`} onClick={onFocus}>
    <label className="sp-chk" onClick={(e) => e.stopPropagation()}>
      <input type="checkbox" aria-label={card.name} checked={ticked} disabled={locked} onChange={onTick} />
    </label>
    <header>
      <span className={`sp-icon ${releases ? "rel" : ""}`}><i className={`ti ${releases ? "ti-versions" : "ti-package"}`} /></span>
      <div><b>{card.name}</b><small title={card.path}>{card.path}</small></div>
    </header>
    <div className="sp-big">{bytes(total)}</div>
    <div className="sp-bar">{counted.map((i) => <i key={i.id} className={`k-${i.kind}`} style={{ width: `${(i.bytes / total) * 100}%` }} title={tr(i.label)} />)}</div>
    <small className="muted">{counted.slice(0, 3).map((i) => `${tr(i.label)} ${bytes(i.bytes)}`).join(" · ")}</small>
    <footer>
      <span className="sp-avs">{card.agents.map((a) => <span key={a} className={`sp-av ${AV[a] ?? ""}`}>{(AV[a] ?? a).toUpperCase()}</span>)}<small>{card.sessions.length} {tr("个会话")}</small></span>
      <span className={`sp-pill ${card.inUse ? "warn" : "mut"}`}>{card.inUse ? tr("正在使用") : `${daysAgo(card.lastActivity)} ${tr("天没用")}`}</span>
    </footer>
    <div className="sp-tags">
      {counted.some((i) => i.blocked === "spaceAnalysis.cleanup.reason.protected") && <span className="sp-pill mut"><i className="ti ti-lock" /> {tr("已保护")}</span>}
      {!locked && <span className="sp-pill ok"><i className="ti ti-refresh" /> {tr("可重新生成")}</span>}
      {note && <span className="sp-pill ai" title={note.note}><i className="ti ti-sparkles" /> {note.keep ? tr("AI：建议保留") : tr("AI 说明")}</span>}
      <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onOpen(); }}>{tr("明细")}</button>
    </div>
  </article>;
}
```

`space/SessionCard.tsx`:

```tsx
import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { SessionSpace } from "../types";

const AV: Record<string, string> = { claude: "cc", codex: "cx", antigravity: "ag" };
const ago = (t: number) => { const d = Math.floor((Date.now() / 1000 - t) / 86400); return d <= 0 ? "今天" : `${d} 天前`; };

type Props = { card: SessionSpace; sharedBytes: number; state: "" | "on" | "dim"; ticked: boolean; onFocus: () => void; onTick: () => void; onOpen: () => void; onArchive: () => void };

export function SessionCard({ card, sharedBytes, state, ticked, onFocus, onTick, onOpen, onArchive }: Props) {
  const { tr } = useI18n();
  const own = card.recordBytes + card.brainBytes || 1;
  const cleanable = card.items.some((i) => !i.blocked);
  const av = AV[card.agent] ?? "";
  return <article className={`sp-card ${state} ${ticked ? "sel" : ""}`} onClick={onFocus}>
    {cleanable && <label className="sp-chk" onClick={(e) => e.stopPropagation()}>
      <input type="checkbox" aria-label={card.title} checked={ticked} onChange={onTick} />
    </label>}
    <header>
      <span className={`sp-av lg ${av}`}>{av.toUpperCase()}</span>
      <div><b title={card.title}>{card.title}</b><small>{card.project || tr("没有项目文件夹")} · {tr(ago(card.updatedAt))}{card.images > 0 && <> · {card.images} {tr("张截图")}</>}</small></div>
    </header>
    <div className="sp-mid"><span className="sp-big sm">{bytes(own)}</span><small className="muted">{tr("自己的")}</small></div>
    <div className="sp-bar">
      <i className="k-record" style={{ width: `${((card.recordBytes - card.imageBytes) / own) * 100}%` }} />
      <i className="k-images" style={{ width: `${(card.imageBytes / own) * 100}%` }} />
      <i className="k-brain" style={{ width: `${(card.brainBytes / own) * 100}%` }} />
    </div>
    <small className="muted">{tr("对话记录")} {bytes(card.recordBytes - card.imageBytes)}{card.imageBytes > 0 && <> · {tr("截图")} {bytes(card.imageBytes)}</>}{card.brainBytes > 0 && <> · {tr("工作文件")} {bytes(card.brainBytes)}</>}</small>
    <div className="sp-tags">
      {card.inUse && <span className="sp-pill warn"><i className="ti ti-player-play" /> {tr("正在进行，不能清理")}</span>}
      {sharedBytes > 0 && <span className="sp-pill mut"><i className="ti ti-link" /> {tr("用到共用")} {bytes(sharedBytes)}</span>}
      {card.agent === "antigravity" && <span className="sp-pill mut">{tr("仅供查看")}</span>}
      {cleanable && <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onOpen(); }}>{tr("明细")}</button>}
      {card.archivable && <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onArchive(); }}>{tr("存档后删除")}</button>}
    </div>
  </article>;
}
```

`space/ItemSheet.tsx`, the per-item view for one card:

```tsx
import { useI18n } from "../../../i18n";
import { Modal } from "../../../ui";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { AiVerdict, LeftoverItem } from "../types";

type Props = { title: string; items: LeftoverItem[]; picked: Set<string>; verdicts: AiVerdict[]; onToggle: (id: string) => void; onClose: () => void };

export function ItemSheet({ title, items, picked, verdicts, onToggle, onClose }: Props) {
  const { tr } = useI18n();
  return <Modal wide title={title} icon="ti-list-details" onClose={onClose}>
    <div className="sp-sheet">
      {items.map((i) => {
        const v = verdicts.find((x) => x.id === i.id);
        return <label key={i.id} className={`sp-sheet-row ${i.blocked ? "locked" : ""}`}>
          <input type="checkbox" checked={picked.has(i.id)} disabled={!!i.blocked} onChange={() => onToggle(i.id)} />
          <div>
            <b>{tr(i.label)}</b>
            <small title={i.path}>{i.path}</small>
            <small className="muted">{tr(i.explain)}</small>
            {i.blocked && <small className="warn">{tr(i.blocked)}</small>}
            {v && <small className="ai"><i className="ti ti-sparkles" /> {v.keep ? tr("AI 建议保留：") : tr("AI 说明：")}{v.note}</small>}
          </div>
          <span>{bytes(i.bytes)}</span>
        </label>;
      })}
    </div>
  </Modal>;
}
```

`space/SpaceSettings.tsx`. Copy the settings row that `LeftoversPanel.tsx` renders now: the fields `inactiveDays`, `checkpointDays`, `slim`, `slimDays`, `auto`, the last-run line, and its save call `saveLeftoverSettings`. Wrap it in `<Modal title={tr("空间设置")} icon="ti-settings" onClose={onClose}>`. Relabel the screenshot switch to `tr("自动压缩旧会话的截图")` and its days to `tr("超过 {n} 天没动的会话")`. Props: `{ settings: LeftoverSettings; onSaved: () => void; onClose: () => void }`.

`SpacePanel.tsx`:

```tsx
import { useCallback, useEffect, useMemo, useState } from "react";
import { useI18n } from "../../i18n";
import { useToast } from "../../ui";
import { formatSpaceBytes as bytes } from "../space-analysis/components/SpaceOverview";
import { reviewSpace, scanLeftovers } from "./api";
import { DeleteDialog } from "./DeleteDialog";
import { LeftoversDialog } from "./LeftoversDialog";
import { ItemSheet } from "./space/ItemSheet";
import { SessionCard } from "./space/SessionCard";
import { SharedCard } from "./space/SharedCard";
import { SpaceOverview } from "./space/SpaceOverview";
import { SpaceSettings } from "./space/SpaceSettings";
import { cardTicks, related, selectedBytes } from "./spaceView";
import { errorMessage, type AiVerdict, type LeftoverItem, type SessionSpace, type SpaceReport } from "./types";

const FIRST = 12;
type Agent = "" | "claude" | "codex" | "antigravity";
type Sort = "worth" | "size" | "idle";

export function SpacePanel() {
  const { tr } = useI18n();
  const toast = useToast();
  const [report, setReport] = useState<SpaceReport | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [agent, setAgent] = useState<Agent>("");
  const [sort, setSort] = useState<Sort>("worth");
  const [focus, setFocus] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [verdicts, setVerdicts] = useState<AiVerdict[]>([]);
  const [asking, setAsking] = useState(false);
  const [sheet, setSheet] = useState<{ title: string; items: LeftoverItem[] } | null>(null);
  const [cleaning, setCleaning] = useState<string[] | null>(null);
  const [archiving, setArchiving] = useState<SessionSpace | null>(null);
  const [settings, setSettings] = useState(false);
  const [showAll, setShowAll] = useState({ shared: false, sessions: false });

  const load = useCallback(async (refresh: boolean) => {
    setLoading(true);
    try { setReport(await scanLeftovers(refresh)); setError(""); } catch (e) { setError(errorMessage(e)); } finally { setLoading(false); }
  }, []);
  useEffect(() => { void load(false); }, [load]);

  const lit = useMemo(() => (report && focus ? related(report, focus) : null), [report, focus]);
  const stateOf = (key: string): "" | "on" | "dim" => (!lit ? "" : key === focus ? "on" : lit.has(key) ? "" : "dim");
  const sharedBytes = useMemo(() => new Map(report?.shared.map((p) => [p.key, p.items.filter((i) => i.kind !== "stale" && i.kind !== "incremental").reduce((n, i) => n + i.bytes, 0)]) ?? []), [report]);

  const shared = useMemo(() => {
    const list = (report?.shared ?? []).filter((p) => !agent || p.agents.includes(agent));
    const size = (key: string) => sharedBytes.get(key) ?? 0;
    const idle = (t: number) => Date.now() / 1000 - t;
    return [...list].sort((a, b) => sort === "size" ? size(b.key) - size(a.key)
      : sort === "idle" ? idle(b.lastActivity) - idle(a.lastActivity)
      : size(b.key) * Math.min(idle(b.lastActivity), 90 * 86400) - size(a.key) * Math.min(idle(a.lastActivity), 90 * 86400));
  }, [report, agent, sort, sharedBytes]);
  const sessions = useMemo(() => (report?.sessions ?? []).filter((s) => !agent || s.agent === agent), [report, agent]);

  const togglePick = (ids: string[]) => setPicked((now) => {
    const next = new Set(now);
    const all = ids.length > 0 && ids.every((id) => next.has(id));
    ids.forEach((id) => (all ? next.delete(id) : next.add(id)));
    return next;
  });
  const toggleOne = (id: string) => setPicked((now) => { const next = new Set(now); if (next.has(id)) next.delete(id); else next.add(id); return next; });

  async function askAi() {
    if (!report) return;
    setAsking(true);
    try {
      const ids = report.shared.flatMap((p) => p.items).filter((i) => !i.blocked).map((i) => i.id);
      const got = await reviewSpace(ids);
      setVerdicts(got);
      const kept = new Set(got.filter((v) => v.keep).map((v) => v.id));
      setPicked((now) => new Set([...now].filter((id) => !kept.has(id))));
      toast(got.length ? tr("AI 给出了 {n} 条建议").replace("{n}", String(got.length)) : tr("AI 没有发现需要保留的项"), "ok");
    } catch (e) { toast(tr(errorMessage(e)), "err"); } finally { setAsking(false); }
  }

  if (!report) return <div className="sp-page">{error ? <p role="alert" className="session-error">{tr(error)}</p> : <p className="session-note"><i className="ti ti-loader spin" /> {tr("正在统计会话空间…")}</p>}</div>;

  const total = selectedBytes(report, picked);
  return <div className="sp-page">
    <div className="sp-toolbar">
      {(["", "claude", "codex", "antigravity"] as Agent[]).map((a) => <button key={a || "all"} className={`sp-chip ${agent === a ? "on" : ""}`} onClick={() => setAgent(a)}>{a === "" ? tr("全部") : a === "claude" ? "Claude Code" : a === "codex" ? "Codex" : "Antigravity"}</button>)}
      <span className="sp-grow" />
      <select value={sort} onChange={(e) => setSort(e.target.value as Sort)} aria-label={tr("排序")}>
        <option value="worth">{tr("最值得清")}</option><option value="size">{tr("最大")}</option><option value="idle">{tr("最久没用")}</option>
      </select>
      <button className="sp-chip ai" disabled={asking} onClick={() => void askAi()}><i className={`ti ${asking ? "ti-loader spin" : "ti-sparkles"}`} /> {tr("AI 分析")}</button>
      <button className="gh sm" disabled={loading} onClick={() => void load(true)} aria-label={tr("重新扫描")}><i className={`ti ti-refresh ${loading ? "spin" : ""}`} /></button>
      <button className="gh sm" onClick={() => setSettings(true)} aria-label={tr("空间设置")}><i className="ti ti-settings" /></button>
    </div>

    <SpaceOverview report={report} />

    <div className="sp-label"><b>{tr("共用空间")}</b><small>{tr("构建产物和依赖 · 清理一次，所有用到它的会话一起释放")}</small></div>
    <div className="sp-grid three">
      {(showAll.shared ? shared : shared.slice(0, FIRST)).map((p) => {
        const ticks = cardTicks(p.items, verdicts);
        return <SharedCard key={p.key} card={p} state={stateOf(`shared:${p.key}`)} verdicts={verdicts}
          ticked={ticks.length > 0 && ticks.every((id) => picked.has(id))}
          onFocus={() => setFocus((f) => (f === `shared:${p.key}` ? null : `shared:${p.key}`))}
          onTick={() => togglePick(ticks)} onOpen={() => setSheet({ title: p.name, items: p.items })} />;
      })}
    </div>
    {shared.length > FIRST && !showAll.shared && <button className="gh sm sp-all" onClick={() => setShowAll((s) => ({ ...s, shared: true }))}>{tr("显示全部")} ({shared.length})</button>}

    <div className="sp-label"><b>{tr("会话")}</b><small>{tr("点一张卡片，看它用到了哪些共用空间")}</small></div>
    <div className="sp-grid two">
      {(showAll.sessions ? sessions : sessions.slice(0, FIRST)).map((s) => {
        const ticks = cardTicks(s.items, verdicts);
        return <SessionCard key={s.id} card={s} state={stateOf(`session:${s.id}`)}
          sharedBytes={s.shared.reduce((n, k) => n + (sharedBytes.get(k) ?? 0), 0)}
          ticked={ticks.length > 0 && ticks.every((id) => picked.has(id))}
          onFocus={() => setFocus((f) => (f === `session:${s.id}` ? null : `session:${s.id}`))}
          onTick={() => togglePick(ticks.length ? ticks : s.items.filter((i) => !i.blocked).map((i) => i.id))}
          onOpen={() => setSheet({ title: s.title, items: s.items })} onArchive={() => setArchiving(s)} />;
      })}
    </div>
    {sessions.length > FIRST && !showAll.sessions && <button className="gh sm sp-all" onClick={() => setShowAll((s) => ({ ...s, sessions: true }))}>{tr("显示全部")} ({sessions.length})</button>}

    <div className="sp-dock">
      <i className="ti ti-circle-check" />
      <div><b>{picked.size ? tr("已选 {n} 项 · 可腾出 {size}").replace("{n}", String(picked.size)).replace("{size}", bytes(total)) : tr("还没选")}</b>
        <small>{tr("删除前会再列一遍让你确认 · 保护名单里的不会删")}</small></div>
      <button className="pr sm danger" disabled={!picked.size} onClick={() => setCleaning([...picked])}><i className="ti ti-trash" />{tr("清理所选…")}</button>
    </div>

    {sheet && <ItemSheet title={sheet.title} items={sheet.items} picked={picked} verdicts={verdicts} onToggle={toggleOne} onClose={() => setSheet(null)} />}
    {cleaning && <LeftoversDialog ids={cleaning} onClose={(changed) => { setCleaning(null); if (changed) { setPicked(new Set()); void load(true); } }} />}
    {archiving && <DeleteDialog ids={[archiving.id]} note={archiving.images > 0 ? tr("这个会话含 {n} 张截图，存档只保留文字，截图不保留。").replace("{n}", String(archiving.images)) : undefined}
      onClose={(changed) => { setArchiving(null); if (changed) void load(true); }} />}
    {settings && <SpaceSettings settings={report.settings} onSaved={() => void load(true)} onClose={() => setSettings(false)} />}
  </div>;
}
```

Append to `sessions.css`. It uses the app's existing variables; check `styles.css` for the names (`--bg`, `--panel`, `--line`, `--text`, `--muted`, `--blue`, `--acc`) and substitute the real ones:

```css
.sp-page{padding:15px;display:flex;flex-direction:column;gap:12px}
.sp-toolbar{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.sp-grow{flex:1}
.sp-chip{font-size:12px;padding:4px 12px;border-radius:14px;border:1px solid var(--line);background:transparent;color:var(--text)}
.sp-chip.on{background:var(--text);color:var(--bg);border-color:transparent}
.sp-chip.ai{border-color:#AFA9EC;color:#534AB7}
.sp-overview{display:grid;grid-template-columns:112px minmax(0,1fr);gap:20px;align-items:center;background:var(--panel);border:1px solid var(--line);border-radius:16px;padding:15px 18px}
.sp-ring-bg{fill:none;stroke:var(--line);stroke-width:14}
.sp-ring-shared{fill:none;stroke:#EF9F27;stroke-width:14}
.sp-ring-own{fill:none;stroke:#7F77DD;stroke-width:14}
.sp-ring-text{font-size:15px;font-weight:600;fill:var(--text)}
.sp-overview-head{display:flex;justify-content:space-between;align-items:baseline}
.sp-legend{display:flex;gap:18px;margin:8px 0 12px;font-size:12px;color:var(--muted)}
.sp-dot{display:inline-block;width:8px;height:8px;border-radius:2px;margin-right:5px}
.sp-dot.shared{background:#EF9F27}.sp-dot.own{background:#7F77DD}
.sp-agents{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px}
.sp-agents b{display:block;font-size:15px;margin:2px 0 4px}
.sp-label{display:flex;align-items:baseline;gap:8px;margin-top:6px}
.sp-label small{color:var(--muted)}
.sp-grid{display:grid;gap:12px}
.sp-grid.three{grid-template-columns:repeat(auto-fill,minmax(230px,1fr))}
.sp-grid.two{grid-template-columns:repeat(auto-fill,minmax(300px,1fr))}
.sp-card{position:relative;background:var(--panel);border:1px solid var(--line);border-radius:14px;padding:14px;cursor:pointer;display:flex;flex-direction:column;gap:6px;transition:opacity .18s,border-color .18s,transform .18s,box-shadow .18s}
.sp-card:hover{border-color:color-mix(in srgb,var(--text) 25%,transparent);transform:translateY(-1px)}
.sp-card.dim{opacity:.3}
.sp-card.on{border-color:var(--blue);box-shadow:0 0 0 3px color-mix(in srgb,var(--blue) 18%,transparent)}
.sp-card.sel{border-color:#BA7517;box-shadow:0 0 0 3px color-mix(in srgb,#EF9F27 22%,transparent)}
.sp-chk{position:absolute;top:12px;right:12px}
.sp-card header{display:flex;gap:9px;align-items:center;padding-right:26px;min-width:0}
.sp-card header div{min-width:0}
.sp-card header b{display:block;font-size:13px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.sp-card header small,.sp-card small{font-size:11px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;display:block}
.sp-icon{width:30px;height:30px;border-radius:9px;background:#FAEEDA;color:#854F0B;display:flex;align-items:center;justify-content:center;flex:none}
.sp-icon.rel{background:#EEEDFE;color:#534AB7}
.sp-big{font-size:22px;font-weight:600;letter-spacing:-.3px}
.sp-big.sm{font-size:18px}
.sp-mid{display:flex;align-items:baseline;gap:6px}
.sp-bar{height:6px;border-radius:3px;display:flex;gap:2px;overflow:hidden;background:var(--line)}
.sp-bar i{display:block;height:100%}
.sp-bar .k-build,.sp-bar .k-environment{background:#EF9F27}.sp-bar .k-releases{background:#AFA9EC}
.sp-bar .k-record{background:#7F77DD}.sp-bar .k-images{background:#AFA9EC}.sp-bar .k-brain{background:#CECBF6}
.sp-bar .cc{background:#D85A30}.sp-bar .cx{background:#378ADD}.sp-bar .ag{background:#639922}
.sp-card footer{display:flex;justify-content:space-between;align-items:center;margin-top:4px}
.sp-avs{display:flex;align-items:center}
.sp-avs small{margin-left:10px}
.sp-av{display:inline-flex;width:22px;height:22px;border-radius:50%;font-size:10px;font-weight:600;align-items:center;justify-content:center;margin-right:-6px;border:2px solid var(--panel);flex:none}
.sp-av.sm{width:16px;height:16px;font-size:8px;margin-right:5px;border:0}
.sp-av.lg{width:28px;height:28px;margin-right:0}
.sp-av.cc{background:#FAECE7;color:#712B13}.sp-av.cx{background:#E6F1FB;color:#0C447C}.sp-av.ag{background:#EAF3DE;color:#27500A}
.sp-tags{display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin-top:4px}
.sp-pill{font-size:11px;padding:2px 8px;border-radius:10px;white-space:nowrap}
.sp-pill.ok{background:#EAF3DE;color:#27500A}.sp-pill.warn{background:#FAEEDA;color:#633806}
.sp-pill.ai{background:#EEEDFE;color:#3C3489}.sp-pill.mut{background:var(--line);color:var(--muted)}
.sp-more{margin-left:auto;opacity:0;transition:opacity .15s}
.sp-card:hover .sp-more,.sp-card:focus-within .sp-more{opacity:1}
.sp-all{align-self:center}
.sp-dock{position:sticky;bottom:0;display:flex;align-items:center;gap:12px;background:var(--panel);border:1px solid var(--line);border-radius:14px;padding:12px 15px;margin-top:6px}
.sp-dock>i{font-size:20px;color:#BA7517}
.sp-dock div{flex:1}
.sp-dock small{display:block;font-size:11px;color:var(--muted)}
.sp-sheet{display:flex;flex-direction:column;gap:2px}
.sp-sheet-row{display:grid;grid-template-columns:20px minmax(0,1fr) auto;gap:10px;align-items:start;padding:10px 4px;border-bottom:1px solid var(--line)}
.sp-sheet-row small{display:block;font-size:11px;color:var(--muted)}
.sp-sheet-row small.warn{color:#BA7517}.sp-sheet-row small.ai{color:#534AB7}
.sp-sheet-row.locked{opacity:.6}
@media (prefers-color-scheme: dark){
  .sp-av.cc{background:#712B13;color:#FAECE7}.sp-av.cx{background:#0C447C;color:#E6F1FB}.sp-av.ag{background:#27500A;color:#EAF3DE}
  .sp-pill.ok{background:#27500A;color:#EAF3DE}.sp-pill.warn{background:#633806;color:#FAEEDA}.sp-pill.ai{background:#3C3489;color:#EEEDFE}
  .sp-icon{background:#633806;color:#FAC775}.sp-icon.rel{background:#3C3489;color:#CECBF6}
}
```

If the app switches themes with a class or attribute rather than the media query, check `styles.css` for how other dark rules are written and use the same selector.

- [ ] **Step 4: Run the tests**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npx vitest run src/features/sessions/SpacePanel.test.tsx src/features/sessions/spaceView.test.ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src/features/sessions/space src/features/sessions/SpacePanel.tsx src/features/sessions/SpacePanel.test.tsx src/features/sessions/sessions.css
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): card-based space page with linked highlights and a selection dock

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 10: Wire the tab, dialogs and translations; remove 残留

**Files:**
- Modify: `src/features/sessions/SessionCatalog.tsx:21-22,119`
- Modify: `src/features/sessions/DeleteDialog.tsx` (optional `note`)
- Modify: `src/features/sessions/LeftoversDialog.tsx` (compression copy)
- Delete: `src/features/sessions/LeftoversPanel.tsx`, `src/features/sessions/LeftoversPanel.test.ts`
- Modify: `src/features/sessions/useLeftoversNotice.ts` (message wording)
- Modify: `src/en.generated.ts`

- [ ] **Step 1: Replace the tab**

In `SessionCatalog.tsx`:
- in `Tab`, change `"leftovers"` to `"space"`;
- in `TABS`, change `["leftovers", "残留", "ti-recycle"]` to `["space", "空间", "ti-chart-donut"]`;
- change `{tab === "leftovers" && <LeftoversPanel />}` to `{tab === "space" && <SpacePanel />}`;
- fix the import.

If the tab key is persisted (search the file for `localStorage` or a saved tab), map a stored `"leftovers"` to `"space"`.

- [ ] **Step 2: DeleteDialog note**

Change the signature to `{ ids, onClose, note }: { ids: string[]; onClose: (changed: boolean) => void; note?: string }`. Render `{note && <p className="session-note warn">{note}</p>}` right after the `.session-modes` radio group.

- [ ] **Step 3: LeftoversDialog copy**

- Title: `t("清理会话空间")`.
- Replace the slimming note with: `t("截图压缩会改写会话记录：截图缩小到模型实际接收的尺寸，格式不变、文字全部保留；客户端正在写的记录会跳过。")`.
- Rename the variable `slimming` to `compressing`.

- [ ] **Step 4: Notice wording**

In `useLeftoversNotice.ts`, change the message to `"已自动清理会话空间，释放 {size}。"`.

- [ ] **Step 5: Delete the old panel**

```bash
git -C D:/Projects/rust/envswitch rm src/features/sessions/LeftoversPanel.tsx src/features/sessions/LeftoversPanel.test.ts
```

- [ ] **Step 6: Translations**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npm run check:i18n`
Expected: it lists the new Chinese strings without English. Add each to `src/en.generated.ts`, following the file's existing format. Use sentence-case English, for example:
- `"空间": "Space"`
- `"共用空间": "Shared space"`
- `"会话自己": "Session's own"`
- `"最值得清": "Most worth clearing"`
- `"AI 分析": "AI review"`
- `"清理所选…": "Clean selected…"`
- `"已选 {n} 项 · 可腾出 {size}": "{n} selected · frees {size}"`
- `"这个会话含 {n} 张截图，存档只保留文字，截图不保留。": "This session has {n} screenshots. The archive keeps the text only, not the screenshots."`

Also add English for the Rust-side labels the page shows:
- `"会话正在进行"`
- `"有会话正在使用这个项目"`
- `"旧发布版本 {name}"` (the label is formatted with the name: add the generic `"更早的发布版本，保留最新 3 个。需要时重新构建即可。"`)
- `"把截图缩小到模型实际接收的尺寸，格式不变、文字全留，照样能查看和续聊。"`
- `"检查点"`

Re-run until it passes.

- [ ] **Step 7: Full checks**

Run each:
- `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npm run typecheck && npx vitest run && npm run check:i18n`
- `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml test --lib`
- `cargo --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml clippy --all-targets -- -D warnings`

Expected: all pass.

- [ ] **Step 8: Commit**

```bash
git -C D:/Projects/rust/envswitch add -A src
git -C D:/Projects/rust/envswitch commit -m "feat(sessions): the 空间 tab replaces 残留

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 11: Check on the real machine

No code. Verify with a release build beside the user's own Stacker (memory: "Verify window startup"), driven over CDP as in the protection task. Delete nothing of the user's.

- [ ] **Step 1: Screenshot quality on real images (before trusting the parameters)**

1. Copy the three largest Codex rollouts and the largest Claude transcript to `C:\Users\simpl\AppData\Local\Temp\claude\s\022500571295\scratchpad\shots\`. For `.zst`, copy the file itself.
2. Write a scratch Rust test or a small `cargo run --example`. It calls `slim::slim_file` on each copy and decodes 10 screenshots before and after to PNG files in that folder.
3. Open pairs with the Read tool and confirm small UI text is still legible.
4. Record the saving per file.
5. If text blurs, raise the PNG path to a lossless-only scale floor, for example never below 1000 px on the long edge. Re-run, and note the change in the spec's 实施记录.

- [ ] **Step 2: Build and open the page**

Run: `eval "$(fnm env --shell bash 2>/dev/null)"; cd /d/Projects/rust/envswitch && npm run tauri build -- --no-bundle` (a release exe only, no installer). Start it in a terminal tab as before:

```powershell
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9333'; & 'D:\Projects\rust\envswitch\src-tauri\target\release\stacker.exe'
```

Open 会话数据 → 空间 and check:
- the overview ring and the per-agent numbers roughly match the measurement (shared ≈ 112 GB, Codex ≈ 9.8 GB, now counted from `.zst` files);
- datluma's card names Claude, Codex and Antigravity sessions;
- clicking a session lights its project card;
- envswitch shows 正在使用 and cannot be ticked;
- a protected folder shows 已保护;
- 明细 lists items;
- AI 分析 returns tags without ticking anything.

Take screenshots for the user.

- [ ] **Step 3: One real clean on a fixture**

1. Create a throwaway project under the scratchpad: `Cargo.toml` plus `target\debug\x.bin` of 5 MB, with a fake Codex session record pointing at it, aged 30 days with `set_modified`.
2. Tick it and clean.
3. Confirm the folder is gone and the totals drop.
4. Remove the fixture.

- [ ] **Step 4: Record**

Append a `## 实施记录（日期）` section to the spec with:
- the real numbers;
- the screenshot savings;
- the scan time (first run and cached);
- anything changed.

Commit:

```bash
git -C D:/Projects/rust/envswitch add docs/superpowers/specs/2026-12-04-session-space-design.md
git -C D:/Projects/rust/envswitch commit -m "docs: record the session space check on the real machine

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

- [ ] **Step 5: Clean up own leftovers**

Delete the scratchpad copies, the example or test harness (if one was added only for Step 1), and the fixture.

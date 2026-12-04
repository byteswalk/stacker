//! Preview → scan again and check → delete or slim, for the ticked leftovers.

use super::model::{LeftoverItem, LeftoverKind, Operation, Scan};
use crate::sessions::footprint::cleanup::{delete_item, CleanupItemResult, CleanupJob};
use crate::sessions::footprint::ledger::ItemPaths;
use crate::space_analysis::protection::{Protection, REASON_PROTECTED};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const PREVIEW_SECONDS: u64 = 600;
/// A screenshot pass freeing less than this is not offered again for the same file.
const SPENT_BELOW: u64 = 1 << 20;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverPreview {
    pub token: String,
    pub items: Vec<LeftoverItem>,
    pub blocked: Vec<LeftoverItem>,
    pub bytes: u64,
}

struct Stored {
    ids: Vec<String>,
    bytes: HashMap<String, u64>,
    created: u64,
}

static PREVIEWS: Mutex<Option<HashMap<String, Stored>>> = Mutex::new(None);
static JOB: Mutex<Option<CleanupJob>> = Mutex::new(None);
/// Held by whichever cleaning runs, by hand or by itself; only one at a time.
static CLEANING: AtomicBool = AtomicBool::new(false);

/// The right to clean, given back when dropped.
pub struct Turn(());

impl Drop for Turn {
    fn drop(&mut self) {
        CLEANING.store(false, Ordering::SeqCst);
    }
}

/// Takes the right to clean, or `None` while another cleaning runs.
pub fn take_turn() -> Option<Turn> {
    CLEANING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| Turn(()))
}

fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(crate::sessions::now());
    format!("{:016x}", h.finish())
}

fn find<'a>(scan: &'a Scan, id: &str) -> Option<&'a LeftoverItem> {
    scan.report
        .shared
        .iter()
        .flat_map(|p| p.items.iter())
        .chain(scan.report.sessions.iter().flat_map(|s| s.items.iter()))
        .find(|i| i.id == id)
}

/// The build folder an old-profiles or incremental-cache item is part of.
pub fn parent_of(id: &str) -> Option<String> {
    let base = id
        .strip_suffix(":stale")
        .or_else(|| id.strip_suffix(":incremental"))?;
    Some(
        base.replacen("|Stale|", "|Build|", 1)
            .replacen("|Incremental|", "|Build|", 1),
    )
}

pub fn preview_with(scan: &Scan, ids: Vec<String>) -> Result<LeftoverPreview, String> {
    if ids.is_empty() {
        return Err("E_REQUEST".into());
    }
    let mut items = Vec::new();
    let mut blocked = Vec::new();
    // Part of a build folder that is cleaned whole anyway.
    let ids: Vec<String> = ids
        .iter()
        .filter(|id| !parent_of(id).is_some_and(|parent| ids.contains(&parent)))
        .cloned()
        .collect();
    for id in &ids {
        let item = find(scan, id).ok_or("E_CHANGED")?;
        if item.blocked.is_some() {
            blocked.push(item.clone());
        } else {
            items.push(item.clone());
        }
    }
    let now = crate::sessions::now();
    let preview = LeftoverPreview {
        token: token(),
        bytes: items.iter().map(|i| i.bytes).sum(),
        items,
        blocked,
    };
    let mut store = PREVIEWS.lock().map_err(crate::sessions::err)?;
    let map = store.get_or_insert_with(HashMap::new);
    map.retain(|_, s| now.saturating_sub(s.created) <= PREVIEW_SECONDS);
    map.insert(
        preview.token.clone(),
        Stored {
            ids: preview.items.iter().map(|i| i.id.clone()).collect(),
            bytes: preview
                .items
                .iter()
                .map(|i| (i.id.clone(), i.bytes))
                .collect(),
            created: now,
        },
    );
    Ok(preview)
}

/// The items to clean, found again in a fresh scan: still there, nothing running inside, and
/// within 1 % of the previewed size (screenshots only need to be there still).
pub fn verify(
    scan: &Scan,
    ids: &[String],
    bytes: &HashMap<String, u64>,
) -> Result<Vec<(LeftoverItem, Operation)>, String> {
    let mut found = Vec::new();
    for id in ids {
        let item = find(scan, id).ok_or("E_CHANGED")?;
        if let Some(reason) = item.blocked.as_deref() {
            return Err(if reason.starts_with("有程序正在运行") {
                "E_APP_RUNNING"
            } else {
                "E_CHANGED"
            }
            .into());
        }
        let before = bytes.get(id).copied().unwrap_or(0);
        if item.kind != LeftoverKind::Images && before.abs_diff(item.bytes) > before / 100 {
            return Err("E_CHANGED".into());
        }
        let operation = scan.operations.get(id).ok_or("E_CHANGED")?;
        found.push((item.clone(), operation.clone()));
    }
    Ok(found)
}

/// Cleans one item. A folder that cannot go (a file in use) does not stop the others.
fn clean_one(
    operation: &Operation,
    protection: &Protection,
) -> (u64, Vec<String>) {
    let mut freed = 0;
    let mut failures = Vec::new();
    for path in &operation.paths {
        if protection.is_protected(path) {
            failures.push(REASON_PROTECTED.to_string());
            continue;
        }
        if operation.slim {
            match super::slim::slim_file(path) {
                Ok(saving) => {
                    // Measuring and shrinking can disagree on an image; one pass that frees
                    // next to nothing means the rest will not shrink either.
                    if saving.bytes < SPENT_BELOW {
                        super::image_cache::mark_spent(path);
                    }
                    freed += saving.bytes;
                }
                Err(code) => failures.push(code),
            }
            continue;
        }
        let (bytes, _, _) = crate::project_junk::size_of(path);
        let one = ItemPaths {
            root: operation.root.clone(),
            paths: vec![path.clone()],
        };
        match delete_item(&one) {
            Ok(()) => freed += bytes,
            Err(code) => {
                // What a partly removed folder still holds was not freed.
                freed += bytes.saturating_sub(crate::project_junk::size_of(path).0);
                failures.push(code);
            }
        }
    }
    (freed, failures)
}

/// Runs the cleaning, reading the protection list first; an unreadable list cleans nothing.
pub fn run_items(
    items: Vec<(LeftoverItem, Operation)>,
    publish: &dyn Fn(&CleanupJob),
) -> CleanupJob {
    match crate::space_analysis::protection::current() {
        Ok(protection) => run_items_with(items, &protection, publish),
        Err(_) => {
            let state = CleanupJob {
                state: "failed".into(),
                total: items.len(),
                error: "E_PROTECTION_DAMAGED".into(),
                ..Default::default()
            };
            publish(&state);
            state
        }
    }
}

/// Runs the cleaning in the calling thread, reporting each step through `publish`.
pub fn run_items_with(
    items: Vec<(LeftoverItem, Operation)>,
    protection: &Protection,
    publish: &dyn Fn(&CleanupJob),
) -> CleanupJob {
    let mut state = CleanupJob {
        state: "running".into(),
        total: items.len(),
        ..Default::default()
    };
    publish(&state);
    for (item, operation) in items {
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
        let (freed, failures) = clean_one(&operation, protection);
        state.freed += freed;
        let all_failed = !failures.is_empty() && freed == 0;
        state.items.push(CleanupItemResult {
            id: item.id.clone(),
            label: item.label.clone(),
            status: if all_failed { "failed" } else { "completed" }.into(),
            detail: match failures.len() {
                0 => String::new(),
                n => format!("{n} 处被占用或无法删除，已跳过：{}", failures[0]),
            },
            freed,
        });
        state.done += 1;
        publish(&state);
    }
    super::scan::invalidate();
    crate::sessions::footprint::ledger::invalidate();
    state.state = if state.items.iter().any(|i| i.status == "failed") {
        "failed"
    } else {
        "completed"
    }
    .into();
    publish(&state);
    state
}

fn publish(job: &CleanupJob) {
    if let Ok(mut slot) = JOB.lock() {
        *slot = Some(job.clone());
    }
}

pub fn job() -> Option<CleanupJob> {
    JOB.lock().ok().and_then(|j| j.clone())
}

pub fn preview(ids: Vec<String>) -> Result<LeftoverPreview, String> {
    let scan = super::scan::cached(false)?;
    preview_with(&scan, ids)
}

/// Starts the job; the fresh scan and the checks run in the background.
pub fn execute(token: String) -> Result<CleanupJob, String> {
    let turn = take_turn().ok_or("E_BUSY")?;
    let stored = PREVIEWS
        .lock()
        .map_err(crate::sessions::err)?
        .get_or_insert_with(HashMap::new)
        .remove(&token)
        .ok_or("E_PREVIEW")?;
    if crate::sessions::now().saturating_sub(stored.created) > PREVIEW_SECONDS {
        return Err("E_PREVIEW".into());
    }
    let started = CleanupJob {
        state: "verifying".into(),
        total: stored.ids.len(),
        ..Default::default()
    };
    publish(&started);
    let mut failed = started.clone();
    std::thread::spawn(move || {
        let _turn = turn;
        let checked = super::scan::run().and_then(|scan| verify(&scan, &stored.ids, &stored.bytes));
        match checked {
            Ok(items) => {
                run_items(items, &publish);
            }
            Err(code) => {
                failed.state = "failed".into();
                failed.error = code;
                publish(&failed);
            }
        }
    });
    Ok(started)
}

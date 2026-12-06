//! Watching the disks: a look every five minutes, and a cleanup of each one that is low.

use super::find::{self, Env};
use super::model::{CheckOutcome, DiskSpace, Progress, RunRecord};
use super::run::{self, System};
use super::settings;
use crate::sessions::leftovers::scan::Env as Guard;
use crate::space_analysis::history::{HistoryItem, HistoryRecord};
use crate::space_analysis::model::{CleanupItemState, CleanupTaskState};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::Emitter;

const FIRST_LOOK: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_secs(120);
/// A disk just cleaned is left alone this long, so one cleanup is not followed by another
/// before anything has changed.
pub const AGAIN_AFTER: u64 = 10 * 60;
/// Used since the last cleanup, this much is reason enough to clean again.
pub const USED_SINCE: u64 = 512 << 20;
/// A disk still low with nothing new on it is tried again this often.
pub const RETRY_EVERY: u64 = 2 * 60 * 60;

/// What the page hears when a cleanup finished, with its record.
pub const EVENT: &str = "low-space-cleaned";
/// What the page hears while one runs: the disk and the step, or nothing once it is over.
pub const PROGRESS_EVENT: &str = "low-space-progress";

const HISTORY_TITLE: &str = "空间不足自动清理";
const PROTECTION_UNREADABLE: &str = "保护名单读取失败，这个磁盘本轮没有清理";
const NO_ADMIN: &str = "Windows 系统临时目录需要管理员权限，没有清理";

const STATE_IDLE: u8 = 0;
const STATE_RUNNING: u8 = 1;
const STATE_CANCELLING: u8 = 2;

/// Single atomic state machine for low-space cleanup (IDLE -> RUNNING -> CANCELLING -> IDLE),
/// eliminating both startup-window lost cancels and shutdown-window stale cancels.
static STATE: AtomicU8 = AtomicU8::new(STATE_IDLE);

fn try_begin_run() -> bool {
    STATE
        .compare_exchange(
            STATE_IDLE,
            STATE_RUNNING,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok()
}

fn finish_run() {
    STATE.store(STATE_IDLE, Ordering::SeqCst);
}

fn request_cancel() -> bool {
    loop {
        match STATE.load(Ordering::SeqCst) {
            STATE_IDLE => return false,
            STATE_CANCELLING => return true,
            STATE_RUNNING => {
                if STATE
                    .compare_exchange(
                        STATE_RUNNING,
                        STATE_CANCELLING,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    return true;
                }
            }
            _ => return false,
        }
    }
}

fn cancel_requested() -> bool {
    STATE.load(Ordering::SeqCst) == STATE_CANCELLING
}

/// Asks the cleanup in progress to stop after the item in hand. False when none runs.
pub fn cancel(app: &tauri::AppHandle) -> bool {
    if !request_cancel() {
        return false;
    }
    if let Some(mut progress) = running() {
        progress.cancelling = true;
        set_running(app, Some(progress));
    }
    true
}
static RUNNING: Mutex<Option<Progress>> = Mutex::new(None);

pub fn running() -> Option<Progress> {
    RUNNING.lock().ok().and_then(|slot| slot.clone())
}

fn set_running(app: &tauri::AppHandle, progress: Option<Progress>) {
    if let Ok(mut slot) = RUNNING.lock() {
        *slot = progress.clone();
    }
    let _ = app.emit(PROGRESS_EVENT, progress);
}

fn same_root(left: &str, right: &str) -> bool {
    find::norm(Path::new(left)) == find::norm(Path::new(right))
}

/// Whether a disk that is low again is cleaned again: not within ten minutes of its last run,
/// and then once more than half a gigabyte has been used since, or two hours have passed.
pub fn due(runs: &[RunRecord], disk: &DiskSpace, now: u64) -> bool {
    let Some(last) = runs.iter().find(|run| same_root(&run.drive, &disk.root)) else {
        return true;
    };
    let since = now.saturating_sub(last.finished_at);
    since >= RETRY_EVERY
        || (since >= AGAIN_AFTER && disk.free.saturating_add(USED_SINCE) < last.free_after)
}

/// The disks to clean now. Asked for from the page, every low disk is.
pub fn low_disks(
    disks: &[DiskSpace],
    threshold_percent: u8,
    runs: &[RunRecord],
    now: u64,
    manual: bool,
) -> Vec<DiskSpace> {
    disks
        .iter()
        .filter(|disk| run::is_low(disk.free, disk.total, threshold_percent))
        .filter(|disk| manual || due(runs, disk, now))
        .cloned()
        .collect()
}

#[cfg(windows)]
fn elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: the token handle is closed once read; the answer is a plain struct the call fills.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
fn elevated() -> bool {
    false
}

pub(super) fn system_env() -> Env {
    let (sessions, roots) = match crate::sessions::commands::annotated_catalog() {
        Ok((sessions, _, roots)) => (sessions, roots),
        Err(error) => {
            log::warn!("low-space cleanup could not read the sessions: {error}");
            (
                Vec::new(),
                crate::sessions::roots::resolve(&Default::default()),
            )
        }
    };
    let mut projects: HashMap<String, (PathBuf, u64)> = HashMap::new();
    for session in &sessions {
        if session.project.path.is_empty() {
            continue;
        }
        let path = PathBuf::from(&session.project.path);
        let entry = projects.entry(find::norm(&path)).or_insert((path, 0));
        entry.1 = entry.1.max(session.updated_at);
    }
    let mut temp_dirs = vec![std::env::temp_dir()];
    if cfg!(windows) && elevated() {
        temp_dirs.extend(run::system_temp());
    }
    Env {
        guard: Guard::system_with(&roots, Default::default()),
        inactive_days: crate::sessions::leftovers::settings::load().inactive_days,
        sessions: projects.into_values().collect(),
        temp_dirs,
        local: dirs::data_local_dir().unwrap_or_default(),
        roaming: dirs::data_dir().unwrap_or_default(),
    }
}

fn history_record(run: &RunRecord) -> HistoryRecord {
    HistoryRecord {
        at: run.finished_at,
        state: CleanupTaskState::Completed,
        released_bytes: run.freed,
        items: run
            .steps
            .iter()
            .flat_map(|step| step.items.iter())
            .map(|item| HistoryItem {
                path: item.path.clone(),
                state: if item.freed == 0 && item.error.is_some() {
                    CleanupItemState::Failed
                } else {
                    CleanupItemState::Completed
                },
                released_bytes: item.freed,
                reason_key: item.error.clone(),
            })
            .collect(),
        title: Some(format!(
            "{HISTORY_TITLE} {}",
            run.drive.trim_end_matches('\\')
        )),
    }
}

/// Resets the run state however a cleanup ends.
struct Busy<'a>(&'a tauri::AppHandle);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        set_running(self.0, None);
        finish_run();
    }
}

fn clean(app: &tauri::AppHandle, low: Vec<DiskSpace>, threshold_percent: u8, manual: bool) {
    let _busy = Busy(app);
    let env = system_env();
    let roots: Vec<String> = super::disks().into_iter().map(|disk| disk.root).collect();
    for disk in low {
        if cancel_requested() {
            break;
        }
        set_running(
            app,
            Some(Progress {
                drive: disk.root.clone(),
                step: None,
                item: None,
                label: None,
                free_start: disk.free,
                free: disk.free,
                goal: run::goal(disk.total, threshold_percent),
                cancelling: false,
            }),
        );
        let protection = match crate::space_analysis::protection::current() {
            Ok(protection) => protection,
            Err(error) => {
                log::warn!("low-space cleanup skipped {}: {error}", disk.root);
                let now = crate::sessions::now();
                let record = RunRecord {
                    drive: disk.root.clone(),
                    at: now,
                    finished_at: now,
                    total: disk.total,
                    free_before: disk.free,
                    free_after: disk.free,
                    freed: 0,
                    manual,
                    steps: Vec::new(),
                    notes: vec![PROTECTION_UNREADABLE.into()],
                    cancelled: false,
                };
                settings::remember(record.clone());
                let _ = app.emit(EVENT, &record);
                continue;
            }
        };
        let on_progress = Box::new(move |progress: Progress| set_running(app, Some(progress)));
        let mut source = System::new(
            disk.root.clone(),
            roots.clone(),
            &env,
            on_progress,
            &cancel_requested,
            protection,
        );
        let now = crate::sessions::now();
        let mut record = run::run_disk(&disk, threshold_percent, manual, now, &mut source);
        let skipped = source.skipped_protected();
        if skipped > 0 {
            record
                .notes
                .push(format!("{skipped} 项在保护名单里，已跳过"));
        }
        let system_temp_here = run::system_temp().is_some_and(|temp| {
            find::disk_of(&temp, &roots).is_some_and(|d| same_root(d, &disk.root))
        });
        if system_temp_here
            && !elevated()
            && run::is_low(record.free_after, record.total, threshold_percent)
        {
            record.notes.push(NO_ADMIN.into());
        }
        log::info!(
            "low-space cleanup on {}: freed={} free {} -> {} manual={}",
            record.drive,
            record.freed,
            record.free_before,
            record.free_after,
            manual
        );
        settings::remember(record.clone());
        crate::space_analysis::history::append_record(history_record(&record));
        crate::space_analysis::known::forget_known();
        let _ = app.emit(EVENT, &record);
    }
}

fn look(app: &tauri::AppHandle) {
    let settings = settings::load();
    if !settings.enabled {
        return;
    }
    let low = low_disks(
        &super::disks(),
        settings.threshold_percent,
        &settings.runs,
        crate::sessions::now(),
        false,
    );
    if low.is_empty() || !try_begin_run() {
        return;
    }
    clean(app, low, settings.threshold_percent, false);
}

/// Looks a minute after start, then every two minutes.
pub fn start(app: tauri::AppHandle) {
    let started = std::thread::Builder::new()
        .name("low-space".into())
        .spawn(move || {
            std::thread::sleep(FIRST_LOOK);
            loop {
                look(&app);
                std::thread::sleep(LOOK_EVERY);
            }
        });
    if let Err(error) = started {
        log::warn!("low-space watch could not start: {error}");
    }
}

pub fn check_now(app: tauri::AppHandle) -> Result<CheckOutcome, String> {
    let settings = settings::load();
    let disks = super::disks();
    let low = low_disks(
        &disks,
        settings.threshold_percent,
        &settings.runs,
        crate::sessions::now(),
        true,
    );
    let outcome = CheckOutcome {
        cleaning: low.iter().map(|disk| disk.root.clone()).collect(),
        disks,
    };
    if low.is_empty() {
        return Ok(outcome);
    }
    if !try_begin_run() {
        return Err("E_BUSY".into());
    }
    let threshold = settings.threshold_percent;
    std::thread::Builder::new()
        .name("low-space-now".into())
        .spawn(move || clean(&app, low, threshold, true))
        .map_err(|error| {
            finish_run();
            error.to_string()
        })?;
    Ok(outcome)
}

#[cfg(test)]
mod cancel_race_tests {
    use super::*;

    #[test]
    fn cancel_during_startup_window_is_not_lost_and_idle_cancel_is_ignored() {
        finish_run();
        // Cancel while idle must return false and must NOT poison the next run
        assert!(!request_cancel());
        assert!(!cancel_requested());

        // Acquire run (simulating check_now before spawning clean)
        assert!(try_begin_run());
        assert!(!try_begin_run(), "second concurrent run must be rejected");
        assert!(!cancel_requested());

        // User cancels immediately during startup window before clean() enters its loop
        assert!(request_cancel());
        assert!(cancel_requested());

        // Finishing the run resets cleanly so a subsequent run starts uncancelled
        finish_run();
        assert!(!cancel_requested());
        assert!(!request_cancel());
        assert!(try_begin_run());
        assert!(!cancel_requested());
        finish_run();
    }
}

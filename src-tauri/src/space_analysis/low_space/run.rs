//! One disk's cleanup: step after step while the disk is still low, and within a step until it
//! has twice the threshold free, so it does not run low again with the next build.

use super::find::{self, Env};
use super::model::{
    Candidate, DiskSpace, ItemRecord, Progress, Removal, RunRecord, Step, StepRecord,
};
use super::remove::{self, Removed};
use crate::space_analysis::protection::{self, Protection};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many items a step lists; the rest are counted.
const LISTED: usize = 100;

/// Where a cleanup gets what it works with; tests give their own.
pub trait Source {
    /// The disk's free bytes now.
    fn free(&self) -> u64;
    /// What this step offers on the disk, in the order it goes.
    fn candidates(&mut self, step: Step) -> Vec<Candidate>;
    fn remove(&self, candidate: &Candidate) -> Removed;
    /// Told where the run starts from and what it cleans towards.
    fn begin(&self, _free: u64, _goal: u64) {}
    /// Told when a step starts looking (no candidate) and before each candidate goes.
    fn progress(&self, _step: Step, _candidate: Option<&Candidate>) {}
    /// Whether the page asked the cleanup to stop.
    fn cancelled(&self) -> bool {
        false
    }
}

pub fn is_low(free: u64, total: u64, threshold_percent: u8) -> bool {
    total > 0 && u128::from(free) * 100 <= u128::from(total) * u128::from(threshold_percent)
}

/// Twice the threshold, but never more than the whole disk.
pub fn goal(total: u64, threshold_percent: u8) -> u64 {
    (u128::from(total) * u128::from(threshold_percent) * 2 / 100).min(u128::from(total)) as u64
}

pub fn run_disk(
    disk: &DiskSpace,
    threshold_percent: u8,
    manual: bool,
    now: u64,
    source: &mut dyn Source,
) -> RunRecord {
    let free_before = source.free();
    let goal = goal(disk.total, threshold_percent);
    source.begin(free_before, goal);
    let mut steps = Vec::new();
    let mut cancelled = false;
    for step in Step::ALL {
        if source.cancelled() {
            cancelled = true;
            break;
        }
        // The next step only while the disk is still low.
        if step != Step::IdleBuild && !is_low(source.free(), disk.total, threshold_percent) {
            break;
        }
        source.progress(step, None);
        let candidates = source.candidates(step);
        if candidates.is_empty() {
            continue;
        }
        let mut record = StepRecord {
            step,
            freed: 0,
            items: Vec::new(),
            more: 0,
        };
        for candidate in candidates {
            if source.cancelled() {
                cancelled = true;
                break;
            }
            if step.stops_at_goal() && source.free() >= goal {
                break;
            }
            source.progress(step, Some(&candidate));
            let removed = source.remove(&candidate);
            record.freed += removed.bytes;
            if removed.bytes == 0 && removed.reason.is_none() {
                continue;
            }
            if record.items.len() < LISTED {
                record.items.push(ItemRecord {
                    path: candidate.path.to_string_lossy().into_owned(),
                    label: candidate.label.clone(),
                    freed: removed.bytes,
                    error: removed.reason.map(str::to_string),
                });
            } else {
                record.more += 1;
            }
        }
        if !record.items.is_empty() || record.more > 0 {
            steps.push(record);
        }
        if cancelled {
            break;
        }
    }
    // A stop asked for while the last item went still counts: that item stopped short.
    cancelled |= source.cancelled();
    let free_after = source.free();
    RunRecord {
        drive: disk.root.clone(),
        at: now,
        finished_at: crate::sessions::now().max(now),
        total: disk.total,
        free_before,
        free_after,
        freed: steps.iter().map(|s| s.freed).sum(),
        manual,
        steps,
        notes: Vec::new(),
        cancelled,
    }
}

/// Drops what the protection list covers, and says how many went.
pub fn screen(candidates: Vec<Candidate>, protection: &Protection) -> (Vec<Candidate>, usize) {
    let before = candidates.len();
    let kept: Vec<Candidate> = candidates
        .into_iter()
        .filter(|c| !protection.is_protected(&c.path))
        .collect();
    let skipped = before - kept.len();
    (kept, skipped)
}

/// How often the entries of one temporary folder are reported while they go.
const ENTRY_REPORT_EVERY: Duration = Duration::from_millis(250);

/// The real machine: the projects on the disk are found and scanned once, the first time a
/// step asks for them; caches and temporary files are measured when their step comes.
pub struct System<'a> {
    pub disk: String,
    pub roots: Vec<String>,
    pub env: &'a Env,
    pub on_progress: Box<dyn Fn(Progress) + 'a>,
    pub cancel: &'a dyn Fn() -> bool,
    projects: Option<HashMap<Step, Vec<Candidate>>>,
    /// The protection list as the run started; each removal reads it again.
    protection: Protection,
    /// Candidates the protection list kept out.
    skipped: Cell<usize>,
    /// Free bytes at the start and the goal, from `begin`.
    meter: Cell<(u64, u64)>,
    reported: Cell<Option<Instant>>,
}

impl<'a> System<'a> {
    pub fn new(
        disk: String,
        roots: Vec<String>,
        env: &'a Env,
        on_progress: Box<dyn Fn(Progress) + 'a>,
        cancel: &'a dyn Fn() -> bool,
        protection: Protection,
    ) -> Self {
        Self {
            disk,
            roots,
            env,
            on_progress,
            cancel,
            projects: None,
            protection,
            skipped: Cell::new(0),
            meter: Cell::new((0, 0)),
            reported: Cell::new(None),
        }
    }

    pub fn skipped_protected(&self) -> usize {
        self.skipped.get()
    }

    fn report(&self, step: Step, item: Option<&Path>, label: Option<&str>) {
        let (free_start, goal) = self.meter.get();
        self.reported.set(Some(Instant::now()));
        (self.on_progress)(Progress {
            drive: self.disk.clone(),
            step: Some(step),
            item: item.map(|path| path.to_string_lossy().into_owned()),
            label: label.map(str::to_string),
            free_start,
            free: self.free(),
            goal,
            cancelling: (self.cancel)(),
        });
    }

    fn project_candidates(&mut self) -> &mut HashMap<Step, Vec<Candidate>> {
        let disk = self.disk.clone();
        let roots = self.roots.clone();
        let env = self.env;
        self.projects.get_or_insert_with(|| {
            let walked = find::walk_projects(Path::new(&disk), &env.guard);
            let projects = find::projects_on(&disk, &roots, env, walked);
            let reports = find::scan_projects(&projects);
            let all: Vec<Candidate> = projects
                .iter()
                .zip(reports)
                .filter_map(|(project, report)| {
                    report.map(|report| find::project_candidates(project, &report, env))
                })
                .flatten()
                .collect();
            let mut by_step: HashMap<Step, Vec<Candidate>> = HashMap::new();
            for candidate in find::without_nested(all) {
                by_step.entry(candidate.step).or_default().push(candidate);
            }
            by_step
        })
    }
}

impl Source for System<'_> {
    fn free(&self) -> u64 {
        super::space_of(&self.disk).map_or(0, |(_, free)| free)
    }

    fn candidates(&mut self, step: Step) -> Vec<Candidate> {
        let mut found = self.project_candidates().remove(&step).unwrap_or_default();
        match step {
            Step::Caches => found.extend(
                find::known_cache_candidates(&self.disk, &self.roots, self.env)
                    .into_iter()
                    .filter(|c| c.step == Step::Caches),
            ),
            Step::System => {
                found.extend(
                    find::known_cache_candidates(&self.disk, &self.roots, self.env)
                        .into_iter()
                        .filter(|c| c.step == Step::System),
                );
                found.extend(find::system_candidates(&self.disk, &self.roots, self.env));
            }
            Step::RecentTemp => {
                found.extend(find::recent_temp_candidates(
                    &self.disk,
                    &self.roots,
                    self.env,
                ));
            }
            _ => {}
        }
        let (found, skipped) = screen(found, &self.protection);
        self.skipped.set(self.skipped.get() + skipped);
        let mut found = find::without_nested(found);
        find::order(&mut found);
        found
    }

    fn remove(&self, candidate: &Candidate) -> Removed {
        // Read again right before it goes: a protection added mid-run still holds, and a
        // list that cannot be read lets nothing go.
        let free_to_go = protection::current().is_ok_and(|p| !p.is_protected(&candidate.path));
        if !free_to_go {
            return Removed {
                bytes: 0,
                reason: Some(protection::REASON_PROTECTED),
            };
        }
        let env = self.env;
        let idle = match candidate.removal {
            Removal::OldEntries(idle) => idle,
            _ => find::TEMP_AGE,
        };
        // A temporary folder can hold hundreds of entries: each one is checked for a stop,
        // and the page hears which one is going a few times a second.
        remove::remove(
            &candidate.path,
            candidate.removal,
            &|path: &Path, newest| {
                if (self.cancel)() || !find::temp_entry_may_go(path, newest, idle, env) {
                    return false;
                }
                let due = self
                    .reported
                    .get()
                    .map_or(true, |at| at.elapsed() >= ENTRY_REPORT_EVERY);
                if due {
                    self.report(candidate.step, Some(path), Some(&candidate.label));
                }
                true
            },
        )
    }

    fn begin(&self, free: u64, goal: u64) {
        self.meter.set((free, goal));
    }

    fn progress(&self, step: Step, candidate: Option<&Candidate>) {
        self.report(
            step,
            candidate.map(|c| c.path.as_path()),
            candidate.map(|c| c.label.as_str()),
        );
    }

    fn cancelled(&self) -> bool {
        (self.cancel)()
    }
}

/// Where the system keeps its own temporary files, when it is on this disk.
pub fn system_temp() -> Option<PathBuf> {
    std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(|root| PathBuf::from(root).join("Temp"))
}

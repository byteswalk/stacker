use super::classifier::{
    classify_node, detect_project_kinds, detect_projects, is_project_marker_file_name,
    Classification, DetectedProjects,
};
use super::known::CleanupKind;
use super::model::{
    AnalysisSummary, DevelopmentProject, DirectoryNode, LargeFileRow, Paged, ProjectKind,
    ScanErrorSummary, SkippedPathEntry,
};
use super::windows_fs::{
    allocated_size, display_path, file_identity, file_identity_and_links, FileIdentity,
};
use chrono::{DateTime, Utc};
use jwalk::{Parallelism, WalkDir};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
const MAX_PAGE_SIZE: u64 = 200;
/// Files smaller than this get no row of their own, only their share of their folder's size.
/// Every reader of file rows wants files at least this big (large files from 1 GiB, duplicates
/// from 1 MiB); a row for each of the millions of small files on a full drive cost gigabytes.
#[cfg(not(test))]
pub const FILE_ROW_FLOOR: u64 = 1024 * 1024;
/// Tests keep their fixtures small; the rule is the same.
#[cfg(test)]
pub const FILE_ROW_FLOOR: u64 = 10;
const MAX_SKIPPED_PATH_ENTRIES: usize = 2_000;
const VIEW_ONLY: &str = "ViewOnly";

#[derive(Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Default)]
pub struct WalkStats {
    pub files: u64,
    pub directories: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub skipped: u64,
    pub errors: ScanErrorSummary,
    pub(crate) skipped_path_entries: HashMap<(String, String), u64>,
}

impl WalkStats {
    pub(crate) fn skipped_paths(&self) -> u64 {
        self.skipped
            .saturating_add(self.errors.access_denied)
            .saturating_add(self.errors.vanished)
            .saturating_add(self.errors.invalid_target)
            .saturating_add(self.errors.other)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanWalkError {
    Cancelled,
    Failed(String),
}

impl fmt::Display for ScanWalkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("scan cancelled"),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ScanWalkError {}

type NodeId = String;

#[derive(Clone, Debug, Deserialize, Serialize)]
struct NodeRecord {
    node: DirectoryNode,
    identity: Option<FileIdentity>,
    direct_allocated_bytes: u64,
    direct_logical_bytes: u64,
    child_ids: Vec<NodeId>,
    direct_file_names: HashSet<String>,
    #[serde(default)]
    direct_signal_names: HashSet<String>,
    #[serde(default)]
    latest_modified_at: Option<String>,
    #[serde(skip, default = "default_classification")]
    classification: Classification,
}

fn default_classification() -> Classification {
    Classification::view_only(None)
}

pub(crate) struct DirectoryIndexEntry<'a> {
    pub(crate) node: &'a DirectoryNode,
    pub(crate) direct_file_names: &'a HashSet<String>,
}

pub(crate) struct IndexedCleanupNode<'a> {
    pub(crate) node: &'a DirectoryNode,
    pub(crate) classification: &'a Classification,
    pub(crate) identity: Option<FileIdentity>,
    pub(crate) project_root_path: Option<&'a str>,
    pub(crate) project_kind: Option<ProjectKind>,
    pub(crate) project_evidence: Option<&'a HashSet<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct IndexedScanResult {
    summary: AnalysisSummary,
    nodes: HashMap<NodeId, NodeRecord>,
    large_files: Vec<LargeFileRow>,
}

impl IndexedScanResult {
    pub(crate) fn summary(&self) -> AnalysisSummary {
        self.summary.clone()
    }

    pub(crate) fn set_task_id(&mut self, task_id: &str) {
        self.summary.task_id = task_id.to_string();
    }

    pub(crate) fn restore_after_transfer(&mut self) {
        let root_ids = self
            .summary
            .root_nodes
            .iter()
            .map(|node| node.node_id.clone())
            .collect::<Vec<_>>();
        self.annotate_classifications();
        self.summary.root_nodes = root_ids
            .iter()
            .filter_map(|node_id| self.nodes.get(node_id))
            .map(|record| record.node.clone())
            .collect();
    }

    pub(crate) fn directory_entries(&self) -> impl Iterator<Item = DirectoryIndexEntry<'_>> {
        self.nodes.values().map(|record| DirectoryIndexEntry {
            node: &record.node,
            direct_file_names: &record.direct_file_names,
        })
    }

    pub(crate) fn project_root_evidence(
        &self,
        projects: &DetectedProjects,
    ) -> HashMap<String, HashSet<String>> {
        projects
            .roots()
            .iter()
            .filter_map(|project| {
                self.nodes
                    .get(&project.node_id)
                    .map(|record| (project.node_id.clone(), record.direct_file_names.clone()))
            })
            .collect()
    }

    pub(crate) fn cleanup_node(&self, node_id: &str) -> Option<IndexedCleanupNode<'_>> {
        self.nodes.get(node_id).map(|record| {
            let project_record = record
                .classification
                .project_id
                .as_deref()
                .and_then(|project_id| project_id.strip_prefix("project-"))
                .and_then(|project_node_id| self.nodes.get(project_node_id));
            IndexedCleanupNode {
                node: &record.node,
                classification: &record.classification,
                identity: record.identity,
                project_root_path: project_record.map(|project| project.node.path.as_str()),
                project_kind: record.classification.project_kind,
                project_evidence: project_record.map(|project| &project.direct_file_names),
            }
        })
    }

    pub(crate) fn cleanup_candidates(&self) -> Vec<DirectoryNode> {
        let mut nodes = self
            .nodes
            .values()
            .filter(|record| record.node.cleanup_kind.is_some())
            .map(|record| record.node.clone())
            .collect::<Vec<_>>();
        nodes.sort_by(|left, right| {
            right
                .allocated_bytes
                .cmp(&left.allocated_bytes)
                .then_with(|| left.path.cmp(&right.path))
        });
        nodes
    }

    pub(crate) fn snapshot_directories(&self) -> Vec<(String, u64)> {
        let mut rows = self
            .nodes
            .values()
            .map(|record| (record.node.path.clone(), record.node.allocated_bytes))
            .collect::<Vec<_>>();
        rows.sort_by(|left, right| left.0.cmp(&right.0));
        rows
    }

    fn annotate_classifications(&mut self) {
        let projects = detect_projects(self);
        let evidence = self.project_root_evidence(&projects);
        for record in self.nodes.values_mut() {
            let classification = classify_node(&record.node, &projects, &evidence);
            record.node.safety = classification.safety.as_str().into();
            record.node.project_id = classification.project_id.clone();
            record.node.impact_key = classification.impact_key.map(str::to_string);
            record.node.cleanup_kind = (classification.cleanup_kind != CleanupKind::None)
                .then(|| classification.cleanup_kind.as_str().to_string());
            record.classification = classification;
        }
        self.summary.projects = self.development_projects(&projects);
    }

    fn development_projects(&self, projects: &DetectedProjects) -> Vec<DevelopmentProject> {
        let mut artifact_stats = HashMap::<&str, (u64, u32)>::new();
        for record in self.nodes.values() {
            if record.classification.cleanup_kind == CleanupKind::None {
                continue;
            }
            if let Some(project_id) = record.classification.project_id.as_deref() {
                let stats = artifact_stats.entry(project_id).or_default();
                stats.0 = stats.0.saturating_add(record.node.allocated_bytes);
                stats.1 = stats.1.saturating_add(1);
            }
        }

        let mut summaries = projects
            .roots()
            .iter()
            .filter_map(|project| {
                let root = self.nodes.get(&project.node_id)?;
                let mut agent_traces = detect_agent_traces(root);
                for child_id in &root.child_ids {
                    if let Some(child) = self.nodes.get(child_id) {
                        if let Some(trace) = agent_trace_for_directory(&child.node.name) {
                            agent_traces.insert(trace.to_string());
                        }
                        agent_traces.extend(detect_agent_traces(child));
                    }
                }
                let (reclaimable_bytes, artifact_count) = artifact_stats
                    .get(project.project_id.as_str())
                    .copied()
                    .unwrap_or_default();
                Some(DevelopmentProject {
                    project_id: project.project_id.clone(),
                    node_id: project.node_id.clone(),
                    name: root.node.name.clone(),
                    path: root.node.path.clone(),
                    kinds: detect_project_kinds(&root.direct_file_names),
                    allocated_bytes: root.node.allocated_bytes,
                    reclaimable_bytes,
                    artifact_count,
                    agent_traces: {
                        let mut values = agent_traces.into_iter().collect::<Vec<_>>();
                        values.sort();
                        values
                    },
                    has_git_metadata: root.direct_signal_names.contains(".git")
                        || root.child_ids.iter().any(|child_id| {
                            self.nodes
                                .get(child_id)
                                .is_some_and(|child| child.node.name.eq_ignore_ascii_case(".git"))
                        }),
                    last_modified_at: root.latest_modified_at.clone(),
                })
            })
            .collect::<Vec<_>>();
        summaries.sort_by(|left, right| {
            right
                .reclaimable_bytes
                .cmp(&left.reclaimable_bytes)
                .then_with(|| right.allocated_bytes.cmp(&left.allocated_bytes))
                .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
        });
        summaries
    }

    pub(crate) fn children(
        &self,
        parent_id: &str,
        offset: u64,
        limit: u64,
    ) -> Option<Paged<DirectoryNode>> {
        let record = self.nodes.get(parent_id)?;
        let total = record.child_ids.len() as u64;
        let limit = limit.min(MAX_PAGE_SIZE);
        let items = page_slice(&record.child_ids, offset, limit)
            .iter()
            .filter_map(|node_id| self.nodes.get(node_id))
            .map(|child| child.node.clone())
            .collect();

        Some(Paged {
            items,
            offset,
            limit,
            total,
        })
    }

    /// Every file row of at least `min_logical` bytes, unpaged: duplicates have to see them
    /// all (through the page size they saw only the 200 largest files of the whole scan).
    pub(crate) fn files_at_least(&self, min_logical: u64) -> Vec<LargeFileRow> {
        self.large_files
            .iter()
            .filter(|row| row.logical_bytes >= min_logical)
            .cloned()
            .collect()
    }

    pub(crate) fn large_files(
        &self,
        min_bytes: u64,
        offset: u64,
        limit: u64,
    ) -> Paged<LargeFileRow> {
        let limit = limit.min(MAX_PAGE_SIZE);
        let threshold_end = self
            .large_files
            .partition_point(|row| row.allocated_bytes >= min_bytes);
        let matching_files = &self.large_files[..threshold_end];
        let total = matching_files.len() as u64;
        let items = page_slice(matching_files, offset, limit).to_vec();

        Paged {
            items,
            offset,
            limit,
            total,
        }
    }
}

fn page_slice<T>(items: &[T], offset: u64, limit: u64) -> &[T] {
    let start = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(items.len());
    let count = usize::try_from(limit).unwrap_or(usize::MAX);
    let end = start.saturating_add(count).min(items.len());
    &items[start..end]
}

#[derive(Default)]
struct AccountingContext {
    file_ids: HashSet<FileIdentity>,
}

trait WalkVisitor {
    fn directory(&mut self, _path: &Path) {}
    fn file(&mut self, _path: &Path, _metadata: &Metadata, _allocated_bytes: u64) {}
}

struct NoopVisitor;
impl WalkVisitor for NoopVisitor {}

pub fn measure_path<F>(
    path: &Path,
    token: &CancellationToken,
    mut on_progress: F,
) -> Result<WalkStats, ScanWalkError>
where
    F: FnMut(&WalkStats),
{
    let mut stats = WalkStats::default();
    let mut accounting = AccountingContext::default();
    let mut visitor = NoopVisitor;
    walk_path(
        path,
        token,
        &mut accounting,
        &mut stats,
        &mut visitor,
        &mut on_progress,
    )?;
    Ok(stats)
}

pub(crate) fn build_indexed_result<F>(
    targets: &[PathBuf],
    token: &CancellationToken,
    mut on_progress: F,
) -> Result<IndexedScanResult, ScanWalkError>
where
    F: FnMut(&WalkStats),
{
    let mut stats = WalkStats::default();
    let mut accounting = AccountingContext::default();
    let mut builder = IndexBuilder::new(targets);

    for target in targets {
        walk_path(
            target,
            token,
            &mut accounting,
            &mut stats,
            &mut builder,
            &mut on_progress,
        )?;
        on_progress(&stats);
    }

    Ok(builder.finish(stats))
}

fn walk_path<V, F>(
    path: &Path,
    token: &CancellationToken,
    accounting: &mut AccountingContext,
    stats: &mut WalkStats,
    visitor: &mut V,
    on_progress: &mut F,
) -> Result<(), ScanWalkError>
where
    V: WalkVisitor,
    F: FnMut(&WalkStats),
{
    if token.is_cancelled() {
        return Err(ScanWalkError::Cancelled);
    }

    match fs::symlink_metadata(path) {
        Ok(metadata) if is_link_or_reparse_point(&metadata) => {
            record_skip(stats, path, "reparsePoint");
            return Ok(());
        }
        Ok(_) => {}
        Err(error) => {
            record_io_error(stats, path, error.kind());
            return Ok(());
        }
    }

    let traversal_token = token.clone();
    let walker = WalkDir::new(path)
        .parallelism(Parallelism::RayonNewPool(4))
        .skip_hidden(false)
        .follow_links(false)
        .process_read_dir(move |_, _, _, entries| {
            for entry in entries.iter_mut().filter_map(|entry| entry.as_mut().ok()) {
                if traversal_token.is_cancelled() {
                    entry.read_children_path = None;
                    continue;
                }

                if entry.read_children_path.is_some()
                    && (crate::platform::walk_skips(&entry.path())
                        || fs::symlink_metadata(entry.path())
                            .map(|metadata| is_link_or_reparse_point(&metadata))
                            .unwrap_or(true))
                {
                    entry.read_children_path = None;
                }
            }
        });

    let mut entries = walker.into_iter();
    let now = Instant::now();
    let mut last_progress = now.checked_sub(PROGRESS_INTERVAL).unwrap_or(now);

    loop {
        if token.is_cancelled() {
            return Err(ScanWalkError::Cancelled);
        }

        let Some(entry_result) = entries.next() else {
            break;
        };

        match entry_result {
            Ok(entry) => {
                if let Some(error) = entry.read_children_error.as_ref() {
                    record_walk_error(stats, error);
                }

                match fs::symlink_metadata(entry.path()) {
                    Ok(metadata) if is_link_or_reparse_point(&metadata) => {
                        record_skip(stats, entry.path().as_path(), "reparsePoint");
                    }
                    Ok(metadata) if metadata.is_dir() => {
                        stats.directories = stats.directories.saturating_add(1);
                        visitor.directory(entry.path().as_path());
                    }
                    Ok(metadata) if metadata.is_file() => {
                        // Only a file with more than one name can be met twice, so only those
                        // are remembered: one identity per file on a drive of millions was
                        // hundreds of megabytes held through the whole walk.
                        match file_identity_and_links(entry.path().as_path()) {
                            Ok((identity, links))
                                if links > 1 && !accounting.file_ids.insert(identity) =>
                            {
                                record_skip(stats, entry.path().as_path(), "duplicateFile");
                            }
                            Ok(_) => {
                                let allocated_bytes =
                                    allocated_size(entry.path().as_path(), &metadata);
                                stats.files = stats.files.saturating_add(1);
                                stats.logical_bytes =
                                    stats.logical_bytes.saturating_add(metadata.len());
                                stats.allocated_bytes =
                                    stats.allocated_bytes.saturating_add(allocated_bytes);
                                visitor.file(entry.path().as_path(), &metadata, allocated_bytes);
                            }
                            Err(error) => {
                                record_io_error(stats, entry.path().as_path(), error.kind());
                            }
                        }
                    }
                    Ok(_) => {
                        record_skip(stats, entry.path().as_path(), "unsupportedFileType");
                    }
                    Err(error) => record_io_error(stats, entry.path().as_path(), error.kind()),
                }
            }
            Err(error) => record_walk_error(stats, &error),
        }

        if last_progress.elapsed() >= PROGRESS_INTERVAL {
            on_progress(stats);
            last_progress = Instant::now();
        }
    }

    Ok(())
}

struct IndexBuilder {
    targets: Vec<PathBuf>,
    path_ids: HashMap<PathBuf, NodeId>,
    nodes: HashMap<NodeId, NodeRecord>,
    large_files: Vec<LargeFileRow>,
    next_node_id: u64,
}

impl IndexBuilder {
    fn new(targets: &[PathBuf]) -> Self {
        Self {
            targets: targets.to_vec(),
            path_ids: HashMap::new(),
            nodes: HashMap::new(),
            large_files: Vec::new(),
            next_node_id: 1,
        }
    }

    fn allocate_node_id(&mut self) -> NodeId {
        let node_id = format!("node-{}", self.next_node_id);
        self.next_node_id = self.next_node_id.saturating_add(1);
        node_id
    }

    fn finish(mut self, stats: WalkStats) -> IndexedScanResult {
        let root_ids = self
            .targets
            .iter()
            .filter_map(|target| self.path_ids.get(target).cloned())
            .collect::<Vec<_>>();

        aggregate_directories(&root_ids, &mut self.nodes);
        sort_children(&mut self.nodes);
        self.large_files.sort_by(compare_large_files);

        let root_nodes = root_ids
            .iter()
            .filter_map(|node_id| self.nodes.get(node_id))
            .map(|record| record.node.clone())
            .collect();
        let skipped_paths = stats.skipped_paths();
        let mut skipped_path_entries = stats
            .skipped_path_entries
            .into_iter()
            .map(|((path, reason), occurrences)| SkippedPathEntry {
                path,
                reason,
                occurrences,
            })
            .collect::<Vec<_>>();
        skipped_path_entries.sort_by(|left, right| {
            left.path
                .to_lowercase()
                .cmp(&right.path.to_lowercase())
                .then_with(|| left.reason.cmp(&right.reason))
        });
        let listed_skipped_paths = skipped_path_entries
            .iter()
            .fold(0u64, |total, entry| total.saturating_add(entry.occurrences));
        let summary = AnalysisSummary {
            task_id: String::new(),
            targets: self.targets.iter().map(|path| display_path(path)).collect(),
            allocated_bytes: stats.allocated_bytes,
            logical_bytes: stats.logical_bytes,
            file_count: stats.files,
            directory_count: self.nodes.len() as u64,
            skipped_paths,
            skipped_path_entries,
            unlisted_skipped_paths: skipped_paths.saturating_sub(listed_skipped_paths),
            root_nodes,
            projects: Vec::new(),
        };

        let mut result = IndexedScanResult {
            summary,
            nodes: self.nodes,
            large_files: self.large_files,
        };
        result.annotate_classifications();
        result.summary.root_nodes = root_ids
            .iter()
            .filter_map(|node_id| result.nodes.get(node_id))
            .map(|record| record.node.clone())
            .collect();
        result
    }
}

impl WalkVisitor for IndexBuilder {
    fn directory(&mut self, path: &Path) {
        let path = path.to_path_buf();
        if self.path_ids.contains_key(&path) {
            return;
        }

        let parent_id = path
            .parent()
            .and_then(|parent| self.path_ids.get(parent))
            .cloned();
        let node_id = self.allocate_node_id();
        let name = path
            .file_name()
            .filter(|name| !name.is_empty())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_path(&path));
        let record = NodeRecord {
            node: DirectoryNode {
                node_id: node_id.clone(),
                parent_id: parent_id.clone(),
                name,
                path: display_path(&path),
                allocated_bytes: 0,
                logical_bytes: 0,
                child_count: 0,
                safety: VIEW_ONLY.into(),
                project_id: None,
                impact_key: None,
                cleanup_kind: None,
            },
            identity: file_identity(&path).ok(),
            direct_allocated_bytes: 0,
            direct_logical_bytes: 0,
            child_ids: Vec::new(),
            direct_file_names: HashSet::new(),
            direct_signal_names: HashSet::new(),
            latest_modified_at: None,
            classification: Classification::view_only(None),
        };

        self.path_ids.insert(path, node_id.clone());
        self.nodes.insert(node_id.clone(), record);
        if let Some(parent_id) = parent_id {
            if let Some(parent) = self.nodes.get_mut(&parent_id) {
                parent.child_ids.push(node_id);
            }
        }
    }

    fn file(&mut self, path: &Path, metadata: &Metadata, allocated_bytes: u64) {
        let Some(parent_id) = path
            .parent()
            .and_then(|parent| self.path_ids.get(parent))
            .cloned()
        else {
            return;
        };
        let logical_bytes = metadata.len();
        if let Some(parent) = self.nodes.get_mut(&parent_id) {
            parent.direct_allocated_bytes = parent
                .direct_allocated_bytes
                .saturating_add(allocated_bytes);
            parent.direct_logical_bytes = parent.direct_logical_bytes.saturating_add(logical_bytes);
            if let Some(file_name) = path.file_name() {
                let file_name = file_name.to_string_lossy();
                if is_project_marker_file_name(&file_name) {
                    parent.direct_file_names.insert(file_name.to_lowercase());
                }
                if is_agent_trace_file_name(&file_name) || file_name.eq_ignore_ascii_case(".git") {
                    parent.direct_signal_names.insert(file_name.to_lowercase());
                }
            }
            let modified_at = metadata
                .modified()
                .ok()
                .map(DateTime::<Utc>::from)
                .map(|timestamp| timestamp.to_rfc3339());
            if modified_at > parent.latest_modified_at {
                parent.latest_modified_at = modified_at;
            }
        }

        if allocated_bytes.max(logical_bytes) < FILE_ROW_FLOOR {
            return;
        }
        let modified_at = metadata
            .modified()
            .ok()
            .map(DateTime::<Utc>::from)
            .map(|timestamp| timestamp.to_rfc3339());
        let node_id = self.allocate_node_id();
        self.large_files.push(LargeFileRow {
            node_id,
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| display_path(path)),
            path: display_path(path),
            allocated_bytes,
            logical_bytes,
            modified_at,
        });
    }
}

fn aggregate_directories(root_ids: &[NodeId], nodes: &mut HashMap<NodeId, NodeRecord>) {
    let mut stack = root_ids
        .iter()
        .rev()
        .cloned()
        .map(|node_id| (node_id, false))
        .collect::<Vec<_>>();

    while let Some((node_id, expanded)) = stack.pop() {
        let Some(record) = nodes.get(&node_id) else {
            continue;
        };

        if !expanded {
            let child_ids = record.child_ids.clone();
            stack.push((node_id, true));
            stack.extend(
                child_ids
                    .into_iter()
                    .rev()
                    .map(|child_id| (child_id, false)),
            );
            continue;
        }

        let mut allocated_bytes = record.direct_allocated_bytes;
        let mut logical_bytes = record.direct_logical_bytes;
        let mut latest_modified_at = record.latest_modified_at.clone();
        let child_ids = record.child_ids.clone();
        for child_id in &child_ids {
            if let Some(child) = nodes.get(child_id) {
                allocated_bytes = allocated_bytes.saturating_add(child.node.allocated_bytes);
                logical_bytes = logical_bytes.saturating_add(child.node.logical_bytes);
                if child.latest_modified_at > latest_modified_at {
                    latest_modified_at = child.latest_modified_at.clone();
                }
            }
        }

        if let Some(record) = nodes.get_mut(&node_id) {
            record.node.allocated_bytes = allocated_bytes;
            record.node.logical_bytes = logical_bytes;
            record.node.child_count = child_ids.len().min(u32::MAX as usize) as u32;
            record.latest_modified_at = latest_modified_at;
        }
    }
}

fn is_agent_trace_file_name(file_name: &str) -> bool {
    matches!(
        file_name.to_ascii_lowercase().as_str(),
        "agents.md"
            | "claude.md"
            | "gemini.md"
            | ".cursorrules"
            | "opencode.json"
            | "opencode.jsonc"
            | "copilot-instructions.md"
    )
}

fn detect_agent_traces(root: &NodeRecord) -> HashSet<String> {
    root.direct_signal_names
        .iter()
        .filter_map(|name| match name.as_str() {
            "agents.md" => Some("agents"),
            "claude.md" => Some("claude"),
            "gemini.md" => Some("gemini"),
            ".cursorrules" => Some("cursor"),
            "opencode.json" | "opencode.jsonc" => Some("opencode"),
            "copilot-instructions.md" => Some("copilot"),
            _ => None,
        })
        .map(str::to_string)
        .collect()
}

fn agent_trace_for_directory(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        ".codex" => Some("codex"),
        ".claude" => Some("claude"),
        ".cursor" => Some("cursor"),
        ".gemini" => Some("gemini"),
        ".qoder" => Some("qoder"),
        ".trae" => Some("trae"),
        _ => None,
    }
}

fn sort_children(nodes: &mut HashMap<NodeId, NodeRecord>) {
    let sort_keys = nodes
        .iter()
        .map(|(node_id, record)| {
            (
                node_id.clone(),
                (
                    record.node.allocated_bytes,
                    record.node.logical_bytes,
                    record.node.name.to_lowercase(),
                ),
            )
        })
        .collect::<HashMap<_, _>>();

    for record in nodes.values_mut() {
        record.child_ids.sort_by(|left, right| {
            let left_key = &sort_keys[left];
            let right_key = &sort_keys[right];
            right_key
                .0
                .cmp(&left_key.0)
                .then_with(|| right_key.1.cmp(&left_key.1))
                .then_with(|| left_key.2.cmp(&right_key.2))
                .then_with(|| left.cmp(right))
        });
    }
}

fn compare_large_files(left: &LargeFileRow, right: &LargeFileRow) -> std::cmp::Ordering {
    right
        .allocated_bytes
        .cmp(&left.allocated_bytes)
        .then_with(|| right.logical_bytes.cmp(&left.logical_bytes))
        .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
        .then_with(|| left.node_id.cmp(&right.node_id))
}

fn record_skip(stats: &mut WalkStats, path: &Path, reason: &str) {
    stats.skipped = stats.skipped.saturating_add(1);
    record_skipped_path(stats, path, reason);
}

fn record_skipped_path(stats: &mut WalkStats, path: &Path, reason: &str) {
    let key = (display_path(path), reason.to_string());
    if let Some(occurrences) = stats.skipped_path_entries.get_mut(&key) {
        *occurrences = occurrences.saturating_add(1);
    } else if stats.skipped_path_entries.len() < MAX_SKIPPED_PATH_ENTRIES {
        stats.skipped_path_entries.insert(key, 1);
    }
}

fn record_walk_error(stats: &mut WalkStats, error: &jwalk::Error) {
    let path = error.path();
    match error.io_error() {
        Some(error) => {
            if let Some(path) = path {
                record_io_error(stats, path, error.kind());
            } else {
                stats.errors.other = stats.errors.other.saturating_add(1);
            }
        }
        None => {
            stats.errors.other = stats.errors.other.saturating_add(1);
            if let Some(path) = path {
                record_skipped_path(stats, path, "other");
            }
        }
    }
}

fn record_io_error(stats: &mut WalkStats, path: &Path, kind: io::ErrorKind) {
    let reason = match kind {
        io::ErrorKind::PermissionDenied => {
            stats.errors.access_denied = stats.errors.access_denied.saturating_add(1);
            "accessDenied"
        }
        io::ErrorKind::NotFound => {
            stats.errors.vanished = stats.errors.vanished.saturating_add(1);
            "vanished"
        }
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => {
            stats.errors.invalid_target = stats.errors.invalid_target.saturating_add(1);
            "invalidTarget"
        }
        _ => {
            stats.errors.other = stats.errors.other.saturating_add(1);
            "unreadable"
        }
    };
    record_skipped_path(stats, path, reason);
}

#[cfg(windows)]
pub(crate) fn is_link_or_reparse_point(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_link_or_reparse_point(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// True only for a symlink or a junction (mount point) at `path` itself. Other reparse
/// points — WOF-compacted files (`compact /EXE`), OneDrive/cloud files, dedup — are plain
/// files to the user and are not redirections, so they are not reported.
#[cfg(windows)]
pub(crate) fn is_symlink_or_junction(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return false;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated and `data` is a valid out-buffer; the handle is closed.
    let tag = unsafe {
        let mut data: WIN32_FIND_DATAW = std::mem::zeroed();
        let handle = FindFirstFileW(wide.as_ptr(), &mut data);
        if handle == INVALID_HANDLE_VALUE {
            // Unknown reparse point we cannot inspect: treat it as a redirection (fail closed).
            return true;
        }
        FindClose(handle);
        data.dwReserved0
    };
    tag == IO_REPARSE_TAG_SYMLINK || tag == IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(windows))]
pub(crate) fn is_symlink_or_junction(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    #[test]
    fn builds_indexed_result() {
        let fixture = tempfile::tempdir().unwrap();
        let largest = fixture.path().join("largest");
        let smaller = fixture.path().join("smaller");
        let nested = smaller.join("nested");
        std::fs::create_dir(&largest).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(largest.join("large.bin"), vec![0u8; 32]).unwrap();
        std::fs::write(smaller.join("small.bin"), vec![0u8; 8]).unwrap();
        std::fs::write(nested.join("medium.bin"), vec![0u8; 16]).unwrap();

        let result = build_indexed_result(
            &[fixture.path().to_path_buf()],
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        let summary = result.summary();
        let root = &summary.root_nodes[0];
        let children = result.children(&root.node_id, 0, 10).unwrap();

        assert_eq!(summary.file_count, 3);
        assert_eq!(summary.directory_count, 4);
        assert_eq!(root.allocated_bytes, summary.allocated_bytes);
        assert_eq!(root.logical_bytes, 56);
        assert_eq!(children.items[0].name, "largest");
        assert_eq!(
            root.allocated_bytes,
            children
                .items
                .iter()
                .map(|child| child.allocated_bytes)
                .sum::<u64>()
        );
        let large_files = result.large_files(20, 0, 10);
        assert_eq!(large_files.items.len(), 1);
        assert_eq!(large_files.items[0].name, "large.bin");
    }

    #[test]
    fn indexed_results_expose_cleanup_only_for_verified_artifacts() {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("Cargo.toml"), b"[package]").unwrap();
        std::fs::create_dir(fixture.path().join("target")).unwrap();
        std::fs::create_dir(fixture.path().join("uploads")).unwrap();

        let result = build_indexed_result(
            &[fixture.path().to_path_buf()],
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        let root = &result.summary().root_nodes[0];
        let children = result.children(&root.node_id, 0, 10).unwrap();
        let target = children
            .items
            .iter()
            .find(|node| node.name == "target")
            .unwrap();
        let uploads = children
            .items
            .iter()
            .find(|node| node.name == "uploads")
            .unwrap();

        assert_eq!(target.safety, "rebuildable");
        assert_eq!(target.cleanup_kind.as_deref(), Some("wholeDirectory"));
        assert!(target.project_id.is_some());
        assert!(target.impact_key.is_some());
        assert_eq!(uploads.safety, "viewOnly");
        assert_eq!(uploads.cleanup_kind, None);
    }

    #[test]
    fn summary_groups_verified_artifacts_and_configuration_traces_by_project() {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("package.json"), b"{}").unwrap();
        std::fs::write(fixture.path().join("Cargo.toml"), b"[package]").unwrap();
        std::fs::write(fixture.path().join("AGENTS.md"), b"instructions").unwrap();
        std::fs::create_dir(fixture.path().join(".git")).unwrap();
        std::fs::create_dir(fixture.path().join(".github")).unwrap();
        std::fs::write(
            fixture
                .path()
                .join(".github")
                .join("copilot-instructions.md"),
            b"instructions",
        )
        .unwrap();
        std::fs::create_dir(fixture.path().join("node_modules")).unwrap();
        std::fs::write(
            fixture.path().join("node_modules").join("dependency.bin"),
            vec![0u8; 64],
        )
        .unwrap();
        std::fs::create_dir(fixture.path().join("target")).unwrap();
        std::fs::write(
            fixture.path().join("target").join("artifact.bin"),
            vec![0u8; 128],
        )
        .unwrap();

        let result = build_indexed_result(
            &[fixture.path().to_path_buf()],
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        let projects = &result.summary().projects;

        assert_eq!(projects.len(), 1);
        assert_eq!(
            projects[0].kinds,
            vec![ProjectKind::Node, ProjectKind::Rust]
        );
        assert_eq!(projects[0].artifact_count, 2);
        assert!(projects[0].reclaimable_bytes > 0);
        assert!(projects[0].has_git_metadata);
        assert_eq!(projects[0].agent_traces, vec!["agents", "copilot"]);
        assert!(projects[0].last_modified_at.is_some());
    }

    #[test]
    fn a_file_under_the_floor_has_no_row_but_still_counts_in_its_folder() {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("tiny.bin"), vec![0u8; 4]).unwrap();
        std::fs::write(fixture.path().join("big.bin"), vec![0u8; 40]).unwrap();
        let result = build_indexed_result(
            &[fixture.path().to_path_buf()],
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        assert_eq!(result.summary().root_nodes[0].logical_bytes, 44);
        let rows = result.large_files(0, 0, 10);
        assert_eq!(rows.total, 1);
        assert_eq!(rows.items[0].name, "big.bin");
        // Duplicates read every row at or above their own size, with no page limit.
        assert_eq!(result.files_at_least(41).len(), 0);
        assert_eq!(result.files_at_least(40).len(), 1);
    }

    #[test]
    fn paging_is_bounded_and_large_files_are_sorted() {
        let fixture = tempfile::tempdir().unwrap();
        for index in 0..205 {
            let child = fixture.path().join(format!("child-{index:03}"));
            std::fs::create_dir(&child).unwrap();
            std::fs::write(child.join("file.bin"), vec![0u8; index + 10]).unwrap();
        }

        let result = build_indexed_result(
            &[fixture.path().to_path_buf()],
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        let root_id = &result.summary().root_nodes[0].node_id;
        let children = result.children(root_id, 0, u64::MAX).unwrap();
        let files = result.large_files(0, 0, u64::MAX);

        assert_eq!(children.limit, 200);
        assert_eq!(children.items.len(), 200);
        assert_eq!(children.total, 205);
        assert_eq!(files.limit, 200);
        assert_eq!(files.items.len(), 200);
        assert!(files
            .items
            .windows(2)
            .all(|rows| rows[0].allocated_bytes >= rows[1].allocated_bytes));
    }

    #[test]
    fn large_file_threshold_pages_the_sorted_prefix() {
        let result = IndexedScanResult {
            summary: AnalysisSummary::default(),
            nodes: HashMap::new(),
            large_files: [100, 90, 90, 80, 70]
                .into_iter()
                .enumerate()
                .map(|(index, allocated_bytes)| LargeFileRow {
                    node_id: format!("file-{index}"),
                    name: format!("file-{index}.bin"),
                    path: format!("/file-{index}.bin"),
                    allocated_bytes,
                    logical_bytes: allocated_bytes,
                    modified_at: None,
                })
                .collect(),
        };

        let page = result.large_files(90, 1, 2);
        assert_eq!(page.total, 3);
        assert_eq!(page.offset, 1);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].allocated_bytes, 90);
        assert_eq!(page.items[1].allocated_bytes, 90);
        assert_eq!(result.large_files(91, 0, 10).total, 1);
        assert_eq!(result.large_files(101, 0, 10).total, 0);
        assert!(result.large_files(70, 10, 10).items.is_empty());
    }

    #[test]
    fn deeply_nested_directories_are_aggregated_without_recursion() {
        const DEPTH: usize = 25_000;

        let mut nodes = HashMap::with_capacity(DEPTH);
        for index in 0..DEPTH {
            let node_id = format!("node-{index}");
            let child_ids = if index + 1 < DEPTH {
                vec![format!("node-{}", index + 1)]
            } else {
                Vec::new()
            };
            nodes.insert(
                node_id.clone(),
                NodeRecord {
                    node: DirectoryNode {
                        node_id,
                        parent_id: (index > 0).then(|| format!("node-{}", index - 1)),
                        name: index.to_string(),
                        path: format!("/{index}"),
                        allocated_bytes: 0,
                        logical_bytes: 0,
                        child_count: 0,
                        safety: VIEW_ONLY.into(),
                        project_id: None,
                        impact_key: None,
                        cleanup_kind: None,
                    },
                    identity: None,
                    direct_allocated_bytes: 1,
                    direct_logical_bytes: 2,
                    child_ids,
                    direct_file_names: HashSet::new(),
                    direct_signal_names: HashSet::new(),
                    latest_modified_at: None,
                    classification: Classification::view_only(None),
                },
            );
        }

        aggregate_directories(&["node-0".into()], &mut nodes);

        let root = &nodes["node-0"].node;
        assert_eq!(root.allocated_bytes, DEPTH as u64);
        assert_eq!(root.logical_bytes, (DEPTH * 2) as u64);
        assert_eq!(root.child_count, 1);
        assert_eq!(nodes[&format!("node-{}", DEPTH - 1)].node.child_count, 0);
    }

    #[test]
    fn hard_links_across_targets_are_counted_once() {
        let fixture = tempfile::tempdir().unwrap();
        let first = fixture.path().join("first");
        let second = fixture.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let original = first.join("original.bin");
        std::fs::write(&original, vec![0u8; 32]).unwrap();
        std::fs::hard_link(&original, second.join("alias.bin")).unwrap();

        let result =
            build_indexed_result(&[first, second], &CancellationToken::default(), |_| {}).unwrap();

        assert_eq!(result.summary().file_count, 1);
        assert_eq!(result.summary().logical_bytes, 32);
        assert_eq!(result.large_files(0, 0, 10).total, 1);
        let summary = result.summary();
        assert_eq!(summary.skipped_paths, 1);
        assert_eq!(summary.skipped_path_entries.len(), 1);
        assert_eq!(summary.skipped_path_entries[0].reason, "duplicateFile");
        assert_eq!(summary.unlisted_skipped_paths, 0);
    }

    #[test]
    fn measures_files_and_stops_after_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.bin"), vec![0u8; 8]).unwrap();
        std::fs::create_dir(dir.path().join("nested")).unwrap();
        std::fs::write(dir.path().join("nested/b.bin"), vec![0u8; 16]).unwrap();

        let token = CancellationToken::default();
        let stats = measure_path(dir.path(), &token, |_| {}).unwrap();
        assert_eq!(stats.logical_bytes, 24);
        let expected_allocated = [dir.path().join("a.bin"), dir.path().join("nested/b.bin")]
            .iter()
            .map(|path| allocated_size(path, &path.metadata().unwrap()))
            .sum::<u64>();
        assert_eq!(stats.allocated_bytes, expected_allocated);
        assert_eq!(stats.files, 2);

        token.cancel();
        assert!(matches!(
            measure_path(dir.path(), &token, |_| {}),
            Err(ScanWalkError::Cancelled)
        ));
    }

    #[test]
    fn cancellation_from_progress_stops_the_active_walk() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..512 {
            std::fs::write(dir.path().join(format!("{index}.bin")), [0u8]).unwrap();
        }

        let token = CancellationToken::default();
        let callback_token = token.clone();
        let result = measure_path(dir.path(), &token, move |_| callback_token.cancel());

        assert_eq!(result.unwrap_err(), ScanWalkError::Cancelled);
    }

    #[test]
    fn read_errors_are_summarized_instead_of_failing_the_walk() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");

        let stats = measure_path(&missing, &CancellationToken::default(), |_| {}).unwrap();

        assert_eq!(stats.errors.vanished, 1);
        assert_eq!(stats.skipped_paths(), 1);
        assert_eq!(stats.skipped_path_entries.len(), 1);
        assert_eq!(stats.skipped_path_entries.values().copied().sum::<u64>(), 1);
    }

    #[test]
    fn includes_hidden_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".hidden.bin"), vec![0u8; 7]).unwrap();

        let stats = measure_path(dir.path(), &CancellationToken::default(), |_| {}).unwrap();

        assert_eq!(stats.logical_bytes, 7);
        assert_eq!(stats.files, 1);
    }

    #[test]
    fn hard_links_are_not_double_counted() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.bin");
        let alias = dir.path().join("alias.bin");
        std::fs::write(&original, vec![0u8; 32]).unwrap();
        std::fs::hard_link(&original, &alias).unwrap();

        let stats = measure_path(dir.path(), &CancellationToken::default(), |_| {}).unwrap();

        assert_eq!(stats.logical_bytes, 32);
        assert_eq!(
            stats.allocated_bytes,
            allocated_size(&original, &original.metadata().unwrap())
        );
        assert_eq!(stats.files, 1);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn progress_callbacks_are_throttled() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..512 {
            std::fs::write(dir.path().join(format!("{index}.bin")), [0u8]).unwrap();
        }

        let mut reports = Vec::new();
        measure_path(dir.path(), &CancellationToken::default(), |_| {
            reports.push(std::time::Instant::now());
        })
        .unwrap();

        assert!(!reports.is_empty());
        assert!(reports
            .windows(2)
            .all(|pair| pair[1].duration_since(pair[0]) >= Duration::from_millis(120)));
    }

    #[cfg(windows)]
    #[test]
    fn refuses_directory_links() {
        use std::os::windows::fs::symlink_dir;

        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("outside.bin"), vec![0u8; 64]).unwrap();
        let link = dir.path().join("outside-link");
        if symlink_dir(outside.path(), &link).is_err() {
            return;
        }

        let stats = measure_path(dir.path(), &CancellationToken::default(), |_| {}).unwrap();

        assert_eq!(stats.logical_bytes, 0);
        assert_eq!(stats.files, 0);
        assert_eq!(stats.skipped, 1);
    }

    #[cfg(windows)]
    #[test]
    fn only_symlinks_and_junctions_count_as_redirections() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let plain = dir.path().join("plain.txt");
        std::fs::write(&plain, "x".repeat(64 * 1024)).unwrap();
        assert!(!is_symlink_or_junction(&plain));
        assert!(!is_symlink_or_junction(&target));

        let link = dir.path().join("link");
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .is_ok_and(|o| o.status.success());
        if created {
            assert!(is_symlink_or_junction(&link));
        }

        // A WOF-compacted file is a reparse point, but not a redirection.
        let packed = dir.path().join("packed.bin");
        std::fs::write(&packed, "y".repeat(256 * 1024)).unwrap();
        let compacted = std::process::Command::new("compact")
            .args(["/C", "/EXE:XPRESS4K"])
            .arg(&packed)
            .output()
            .is_ok_and(|o| o.status.success());
        let meta = std::fs::symlink_metadata(&packed).unwrap();
        if compacted && is_link_or_reparse_point(&meta) {
            assert!(!is_symlink_or_junction(&packed));
        }
    }
}

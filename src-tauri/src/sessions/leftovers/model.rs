use super::settings::Settings;
use crate::sessions::model::Agent;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftoverKind {
    /// Build outputs, dependencies and tool caches in the project: made again by a build.
    Build,
    /// Parts of a Rust `target` that have not been built for a while, in a project in use.
    Stale,
    /// Cargo's incremental cache in a project in use: the next build is slower without it,
    /// and an agent waiting on a slow build may time out and try again, so it is not ticked.
    Incremental,
    /// A virtual environment: rebuilt only by downloading every package again.
    Environment,
    /// Older release folders beyond the newest three.
    Releases,
    /// The scratch folders Claude made for the project's sessions.
    Temp,
    /// Claude's file snapshots for rewinding the project's old sessions.
    #[allow(dead_code)] // built again by the session cards
    Checkpoints,
    /// Screenshots inside the transcripts of the project's old sessions.
    #[allow(dead_code)] // built again by the session cards
    Images,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverItem {
    pub id: String,
    pub kind: LeftoverKind,
    pub label: String,
    pub explain: String,
    /// What the page shows for where it is.
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    /// Ticked by default, and what the automatic cleanup takes.
    pub recommended: bool,
    /// Why it cannot be cleaned now.
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedSpace {
    pub key: String,
    pub name: String,
    pub path: String,
    pub agents: Vec<Agent>,
    /// Ids of the sessions that worked in this project.
    pub sessions: Vec<String>,
    /// The newest of the project's sessions and of its build outputs (Unix seconds).
    pub last_activity: u64,
    pub active: bool,
    /// A session linked to the project was updated within the last hour.
    pub in_use: bool,
    /// Why the project's own folder was not looked into.
    pub skipped: Option<String>,
    pub items: Vec<LeftoverItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSpace {
    pub id: String,
    pub agent: Agent,
    pub title: String,
    pub project: String,
    /// Keys of the shared spaces the session worked in.
    pub shared: Vec<String>,
    pub updated_at: u64,
    pub in_use: bool,
    pub record_bytes: u64,
    pub image_bytes: u64,
    pub images: u64,
    pub brain_bytes: u64,
    pub archivable: bool,
    pub items: Vec<LeftoverItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTotal {
    pub agent: Agent,
    pub sessions: usize,
    pub bytes: u64,
    pub image_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceReport {
    pub shared: Vec<SharedSpace>,
    pub sessions: Vec<SessionSpace>,
    pub shared_total: u64,
    pub own_total: u64,
    pub agents: Vec<AgentTotal>,
    pub recommended: u64,
    pub disk_free: Option<u64>,
    pub scanned_at: u64,
    pub settings: Settings,
}

/// What cleaning one item does; kept on the backend, the page only names the item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// Every path must stay inside this folder.
    pub root: PathBuf,
    pub paths: Vec<PathBuf>,
    /// Rewrite the transcripts without their screenshots instead of deleting anything.
    pub slim: bool,
}

pub struct Scan {
    pub report: SpaceReport,
    pub operations: std::collections::HashMap<String, Operation>,
}

//! Groups sessions by the projects they worked in, and lists what each shared project space
//! holds: build outputs, environments and old release folders.

use super::model::{
    AgentTotal, LeftoverItem, LeftoverKind, Operation, Scan, SessionSpace, SharedSpace, SpaceReport,
};
use super::settings::Settings;
use super::slim;
use crate::project_junk::{self, JunkKind};
use crate::sessions::model::{Agent, Roots, Session};
use crate::space_analysis::protection::Protection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: u64 = 86_400;
/// Smaller items are not listed: a 3 KB `__pycache__` is not worth a line.
const MIN_ITEM: u64 = 1 << 20;
const SCAN_WORKERS: usize = 4;
const CACHE_FOR: Duration = Duration::from_secs(300);
pub const ORPHAN_KEY: &str = "orphan-temp";
/// A session updated this recently is at work.
pub const IN_USE_SECONDS: u64 = 3600;
pub const BLOCK_SESSION_IN_USE: &str = "会话正在进行";
pub const BLOCK_PROJECT_IN_USE: &str = "有会话正在使用这个项目";

/// The machine as the scan sees it; tests give their own.
pub struct Env {
    pub now: u64,
    /// `%TEMP%\claude`, where Claude keeps a scratch folder per session.
    pub temp_claude: PathBuf,
    /// `<Claude data>\file-history`, one folder of snapshots per session.
    pub file_history: PathBuf,
    /// Antigravity's per-conversation folders, holding the tool-call logs.
    pub brain: PathBuf,
    /// A project here or above it would be everything the user has.
    pub home: PathBuf,
    /// A project inside one of these, or containing one, is not looked into: the system,
    /// programs, app data and the agents' own data folders.
    pub protected: Vec<PathBuf>,
    pub running: Vec<PathBuf>,
    /// What the user asked never to be touched; every delete checks it.
    pub protection: Protection,
}

impl Env {
    pub fn system(roots: &Roots) -> Result<Env, String> {
        Ok(Env::system_with(
            roots,
            crate::space_analysis::protection::current()?,
        ))
    }

    /// The machine with the protection list the caller already holds. low_space passes a
    /// placeholder: it reads `protection::current()` itself per disk and before each removal,
    /// so the list in this Env must not be relied on there.
    pub fn system_with(roots: &Roots, protection: Protection) -> Env {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let protected = [
            var("SystemRoot"),
            var("ProgramFiles"),
            var("ProgramFiles(x86)"),
            var("ProgramData"),
            dirs::data_dir(),
            dirs::data_local_dir(),
            Some(std::env::temp_dir()),
            Some(PathBuf::from(&roots.claude)),
            Some(PathBuf::from(&roots.codex)),
            (!roots.antigravity.is_empty())
                .then(|| PathBuf::from(&roots.antigravity).join("brain")),
        ]
        .into_iter()
        .flatten()
        .chain(crate::platform::system_roots())
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
        Env {
            now: crate::sessions::now(),
            temp_claude: std::env::temp_dir().join("claude"),
            file_history: PathBuf::from(&roots.claude).join("file-history"),
            brain: PathBuf::from(&roots.antigravity).join("brain"),
            home: dirs::home_dir().unwrap_or_default(),
            protected,
            running: crate::sessions::footprint::processes::running_images(),
            protection,
        }
    }
}

/// Image sizes are counted in the decompressed stream; a `.zst` transcript holds them at about
/// 3/4 of that (base64 barely compresses) and never more than the file itself.
pub(super) fn on_disk(path: &Path, bytes: u64, estimate: u64) -> (u64, u64) {
    if !crate::sessions::rollout::is_zst(path) {
        return (bytes, estimate);
    }
    let cap = std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX);
    let scale = |n: u64| (n / 4 * 3).min(cap);
    (scale(bytes), scale(estimate))
}

/// `.` and `..` resolved without touching the disk; the prefix and root stay.
pub(super) fn lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::Prefix(_) | Component::RootDir) => {}
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn norm(path: &Path) -> String {
    let text = lexical(path).to_string_lossy().replace('/', "\\");
    text.strip_prefix("\\\\?\\")
        .unwrap_or(&text)
        .trim_end_matches('\\')
        .to_lowercase()
}

pub(super) fn inside(child: &str, parent: &str) -> bool {
    !parent.is_empty() && (child == parent || child.starts_with(&format!("{parent}\\")))
}

/// Why a project's own folder is not looked into.
pub fn why_skipped(path: &Path, env: &Env) -> Option<&'static str> {
    if path.as_os_str().is_empty() {
        return Some("没有记录工作目录");
    }
    if !path.is_dir() {
        return Some("目录已不存在");
    }
    let here = norm(path);
    if path.parent().is_none() || here.len() <= 3 || crate::platform::is_volume_root(path) {
        return Some("是磁盘根目录");
    }
    if inside(&norm(&env.home), &here) {
        return Some("是用户主目录或它的上级");
    }
    // Only the folders themselves: a real project inside one still counts.
    let gathering = [
        Some(env.home.join("Desktop")),
        Some(env.home.join("Downloads")),
        dirs::desktop_dir(),
        dirs::download_dir(),
    ];
    if gathering.iter().flatten().any(|dir| norm(dir) == here) {
        return Some("是桌面或下载文件夹");
    }
    let protected = env.protected.iter().map(|root| norm(root));
    for root in protected {
        if inside(&here, &root) || inside(&root, &here) {
            return Some("在系统、程序或智能体自己的数据目录里");
        }
    }
    None
}

/// Claude names each session's scratch folder after the session; nothing else is taken.
fn is_session_id(name: &str) -> bool {
    name.len() == 36
        && name.chars().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// One path component that cannot leave the folder it is joined to.
pub(super) fn plain_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

/// Session id → its scratch folders under `%TEMP%\claude\<project>\`.
fn temp_folders(temp_claude: &Path) -> HashMap<String, Vec<PathBuf>> {
    let mut found: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let Ok(projects) = std::fs::read_dir(temp_claude) else {
        return found;
    };
    for project in projects.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let Ok(sessions) = std::fs::read_dir(&project) else {
            continue;
        };
        for folder in sessions.flatten().map(|e| e.path()) {
            let name = folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            if folder.is_dir() && is_session_id(&name) {
                found.entry(name).or_default().push(folder);
            }
        }
    }
    found
}

struct Builder<'a> {
    key: String,
    items: Vec<LeftoverItem>,
    operations: &'a mut HashMap<String, Operation>,
    running: &'a [String],
    protection: &'a Protection,
    /// Why everything in this card is held back, when a session is at work.
    block: Option<&'static str>,
}

impl Builder<'_> {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        kind: LeftoverKind,
        part: &str,
        label: String,
        explain: &str,
        shown: String,
        (bytes, files): (u64, u64),
        recommended: bool,
        operation: Operation,
    ) {
        if bytes < MIN_ITEM || operation.paths.is_empty() {
            return;
        }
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
            .or_else(|| {
                operation.paths.iter().find_map(|path| {
                    let path = norm(path);
                    self.running
                        .iter()
                        .find(|image| inside(image, &path))
                        .map(|image| {
                            let name = image.rsplit('\\').next().unwrap_or(image);
                            format!("有程序正在运行：{name}")
                        })
                })
            });
        let id = format!("{}|{kind:?}|{part}", self.key);
        self.items.push(LeftoverItem {
            id: id.clone(),
            kind,
            label,
            explain: explain.to_string(),
            path: shown,
            bytes,
            files,
            recommended: recommended && blocked.is_none(),
            blocked,
        });
        self.operations.insert(id, operation);
    }
}

/// Folders a build writes into every time it runs, so their write time says when the project
/// was last built. `node_modules` is not one: it is written when packages are installed and
/// only read after that.
fn written_by_builds(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "target"
                    | "dist"
                    | "build"
                    | "out"
                    | ".next"
                    | ".nuxt"
                    | ".svelte-kit"
                    | ".output"
                    | "bin"
                    | "obj"
            )
        })
}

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
        let Some(session) = by_id.get(id.as_str()) else {
            continue;
        };
        for root in roots {
            let key = norm(root);
            by_key
                .entry(key.clone())
                .or_insert_with(|| Group {
                    name: root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| root.to_string_lossy().into_owned()),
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

pub fn scan_with(sessions: &[Session], settings: &Settings, env: &Env) -> Scan {
    let inactive_after = env
        .now
        .saturating_sub(u64::from(settings.inactive_days) * DAY);
    let running: Vec<String> = env.running.iter().map(|p| norm(p)).collect();
    let mut temp = temp_folders(&env.temp_claude);
    let links = super::links::link(sessions, env);
    let groups = groups(sessions, &links);

    // Each project folder is looked into once, four at a time.
    let skipped: Vec<Option<&'static str>> =
        groups.iter().map(|g| why_skipped(&g.path, env)).collect();
    let roots: Vec<String> = groups
        .iter()
        .zip(&skipped)
        .filter(|(_, skip)| skip.is_none())
        .map(|(g, _)| g.key.clone())
        .collect();
    let junk: Vec<Option<project_junk::JunkReport>> = {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results: Mutex<Vec<Option<project_junk::JunkReport>>> =
            Mutex::new((0..groups.len()).map(|_| None).collect());
        std::thread::scope(|scope| {
            for _ in 0..SCAN_WORKERS.min(groups.len()) {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(group) = groups.get(i) else { break };
                    if skipped[i].is_none() {
                        let report = project_junk::scan(&group.path).ok();
                        if let Ok(mut rows) = results.lock() {
                            rows[i] = report;
                        }
                    }
                });
            }
        });
        results.into_inner().unwrap_or_default()
    };

    // A project is in use when a session is at work in it or in a project around it.
    let at_work: Vec<&String> = groups
        .iter()
        .filter(|g| {
            g.sessions
                .iter()
                .any(|s| s.updated_at + IN_USE_SECONDS >= env.now)
        })
        .map(|g| &g.key)
        .collect();

    let mut operations = HashMap::new();
    let mut shared = Vec::new();
    for ((group, skip), junk) in groups.iter().zip(&skipped).zip(junk) {
        // A folder inside another project's folder belongs to the deeper project.
        let deeper: Vec<&String> = roots
            .iter()
            .filter(|root| *root != &group.key && inside(root, &group.key))
            .collect();
        let junk_items: Vec<project_junk::JunkItem> = junk
            .map(|report| report.items)
            .unwrap_or_default()
            .into_iter()
            .filter(|item| !item.id.ends_with("*.log"))
            .filter(|item| {
                !deeper
                    .iter()
                    .any(|root| inside(&norm(Path::new(&item.path)), root))
            })
            .collect();
        let sessions_newest = group
            .sessions
            .iter()
            .map(|s| s.updated_at)
            .max()
            .unwrap_or(0);
        let builds_newest = junk_items
            .iter()
            .filter(|item| !matches!(item.kind, JunkKind::Environment))
            .map(|item| item.newest)
            .max()
            .unwrap_or(0);
        let last_activity = sessions_newest.max(builds_newest);
        let active = last_activity >= inactive_after;

        let in_use = at_work.iter().any(|root| inside(&group.key, root));
        let mut builder = Builder {
            key: group.key.clone(),
            items: Vec::new(),
            operations: &mut operations,
            running: &running,
            protection: &env.protection,
            block: in_use.then_some(BLOCK_PROJECT_IN_USE),
        };
        // Only the folders beyond the newest three are offered; the scan already left out the newest.
        // A folder whose name carries no version is never offered: the rule cannot tell its age.
        let version = |i: &project_junk::JunkItem| {
            project_junk::version_of(i.id.rsplit('/').next().unwrap_or(&i.id))
        };
        let mut releases: Vec<&project_junk::JunkItem> = junk_items
            .iter()
            .filter(|i| matches!(i.kind, JunkKind::Releases) && version(i).is_some())
            .collect();
        releases.sort_by_key(|i| std::cmp::Reverse(version(i)));
        let kept_extra: std::collections::HashSet<&str> =
            releases.iter().take(2).map(|i| i.id.as_str()).collect();
        for item in &junk_items {
            let path = PathBuf::from(&item.path);
            if matches!(item.kind, JunkKind::Releases) {
                if version(item).is_some() && !kept_extra.contains(item.id.as_str()) {
                    let name = item.id.rsplit('/').next().unwrap_or(&item.id);
                    builder.push(
                        LeftoverKind::Releases,
                        &item.id,
                        format!("旧发布版本 {name}"),
                        "更早的发布版本，保留最新 3 个。需要时重新构建即可。",
                        item.path.clone(),
                        (item.bytes, item.files),
                        false,
                        Operation {
                            root: group.path.clone(),
                            paths: vec![path],
                            slim: false,
                        },
                    );
                }
                continue;
            }
            let environment = matches!(item.kind, JunkKind::Environment);
            let kind = if environment {
                LeftoverKind::Environment
            } else {
                LeftoverKind::Build
            };
            builder.push(
                kind,
                &item.id,
                format!("{}（{}）", item.label, item.id),
                &item.explain,
                item.path.clone(),
                (item.bytes, item.files),
                // A project in use still gives up a build folder nothing was built into lately.
                !environment
                    && item.recommended
                    && (!active || (written_by_builds(&path) && item.newest < inactive_after)),
                Operation {
                    root: group.path.clone(),
                    paths: vec![path.clone()],
                    slim: false,
                },
            );
            if active && item.newest >= inactive_after && !item.parts.is_empty() {
                let stale: Vec<(PathBuf, u64, u64)> = item
                    .parts
                    .iter()
                    .filter(|part| part.bytes > 0 && part.newest < inactive_after)
                    .map(|part| (part.path.clone(), part.bytes, part.files))
                    .collect();
                let shown: Vec<String> = stale
                    .iter()
                    .map(|(p, _, _)| p.to_string_lossy().into_owned())
                    .collect();
                builder.push(
                    LeftoverKind::Stale,
                    &format!("{}:stale", item.id),
                    "很久没编译过的构建配置".into(),
                    "项目还在用，只删很久没编译过的构建配置；正在用的那一套留着，下次编译仍然快。",
                    shown.join("  "),
                    (
                        stale.iter().map(|s| s.1).sum(),
                        stale.iter().map(|s| s.2).sum(),
                    ),
                    true,
                    Operation {
                        root: group.path.clone(),
                        paths: stale.into_iter().map(|s| s.0).collect(),
                        slim: false,
                    },
                );
                let caches: Vec<(PathBuf, u64, u64)> = item
                    .parts
                    .iter()
                    .filter(|part| part.newest >= inactive_after)
                    .filter_map(|part| part.incremental.clone())
                    .collect();
                builder.push(
                    LeftoverKind::Incremental,
                    &format!("{}:incremental", item.id),
                    "增量编译缓存".into(),
                    "删掉后下一次编译会慢一些（依赖不用重编）。项目还在用，智能体编译变慢可能超时重试，所以默认不勾。",
                    caches
                        .iter()
                        .map(|c| c.0.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("  "),
                    (caches.iter().map(|c| c.1).sum(), caches.iter().map(|c| c.2).sum()),
                    false,
                    Operation {
                        root: group.path.clone(),
                        paths: caches.into_iter().map(|c| c.0).collect(),
                        slim: false,
                    },
                );
            }
        }

        let mut items = builder.items;
        items.sort_by_key(|item| std::cmp::Reverse(item.bytes));
        shared.push(SharedSpace {
            key: group.key.clone(),
            name: group.name.clone(),
            path: group.path.to_string_lossy().into_owned(),
            agents: group
                .sessions
                .iter()
                .map(|s| s.agent)
                .fold(Vec::new(), |mut list, agent| {
                    if !list.contains(&agent) {
                        list.push(agent);
                    }
                    list
                }),
            sessions: group.sessions.iter().map(|s| s.id.clone()).collect(),
            last_activity,
            active,
            in_use,
            skipped: skip.map(str::to_string),
            items,
        });
    }

    let slim_after = env.now.saturating_sub(u64::from(settings.slim_days) * DAY);
    let checkpoints_after = env
        .now
        .saturating_sub(u64::from(settings.checkpoint_days) * DAY);
    let linked: HashMap<&str, &Vec<PathBuf>> = links
        .iter()
        .map(|(id, roots)| (id.as_str(), roots))
        .collect();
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
        let mut found = slim::Measure::default();
        let mut brain_bytes = 0;
        if s.agent == Agent::Antigravity {
            if plain_component(&s.native_id) {
                brain_bytes = project_junk::size_of(&env.brain.join(&s.native_id)).0;
            }
        } else {
            let transcripts: Vec<PathBuf> = std::iter::once(&s.path)
                .chain(&s.copies)
                .map(PathBuf::from)
                .collect();
            for t in &transcripts {
                let f = super::image_cache::images_in(t);
                let (bytes, estimate) = on_disk(t, f.bytes, f.estimate);
                found.bytes += bytes;
                found.images += f.images;
                found.shrinkable += f.shrinkable;
                found.estimate += estimate;
            }
            if found.shrinkable > 0 {
                builder.push(
                    LeftoverKind::Images,
                    "images",
                    format!("压缩 {} 张截图", found.shrinkable),
                    "把截图缩小到模型实际接收的尺寸，格式不变、文字全留，照样能查看和续聊。",
                    format!("{} 张截图", found.shrinkable),
                    (found.estimate, found.shrinkable),
                    settings.slim && s.updated_at < slim_after,
                    Operation {
                        root: common_root(&transcripts),
                        paths: transcripts.clone(),
                        slim: true,
                    },
                );
            }
        }
        if s.agent == Agent::Claude {
            let folders = temp.remove(&s.native_id.to_lowercase()).unwrap_or_default();
            let (bytes, files) = folders
                .iter()
                .map(|f| project_junk::size_of(f))
                .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            builder.push(
                LeftoverKind::Temp,
                "temp",
                "会话临时目录".into(),
                "Claude 为会话准备的草稿目录，会话结束后就用不上了。",
                folders
                    .first()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                (bytes, files),
                s.updated_at < inactive_after,
                Operation {
                    root: env.temp_claude.clone(),
                    paths: folders,
                    slim: false,
                },
            );
            let history = env.file_history.join(&s.native_id);
            if is_session_id(&s.native_id.to_lowercase()) && history.is_dir() {
                let (bytes, files, _) = project_junk::size_of(&history);
                builder.push(
                    LeftoverKind::Checkpoints,
                    "checkpoints",
                    "检查点".into(),
                    "用于回退文件改动的快照；删除后这个会话不能再回退，但仍可查看和续聊。",
                    history.to_string_lossy().into_owned(),
                    (bytes, files),
                    s.updated_at < checkpoints_after,
                    Operation {
                        root: env.file_history.clone(),
                        paths: vec![history],
                        slim: false,
                    },
                );
            }
        }
        let shared_keys: Vec<String> = linked
            .get(s.id.as_str())
            .map(|r| r.iter().map(|p| norm(p)).collect())
            .unwrap_or_default();
        let project = linked
            .get(s.id.as_str())
            .and_then(|r| r.first())
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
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
            image_bytes: found.bytes.min(s.bytes),
            images: found.images,
            brain_bytes,
            archivable: !in_use && matches!(s.agent, Agent::Claude | Agent::Codex),
            items,
        });
    }
    cards.sort_by_key(|c| std::cmp::Reverse(c.record_bytes + c.brain_bytes));

    // Scratch folders of sessions Claude no longer lists. Those of sessions with a card were
    // taken above; sessions without one (automation) keep theirs in this pass.
    let orphans: Vec<(PathBuf, u64, u64)> = temp
        .into_values()
        .flatten()
        .filter_map(|folder| {
            let (bytes, files, newest) = project_junk::size_of(&folder);
            (newest < inactive_after).then_some((folder, bytes, files))
        })
        .collect();
    if !orphans.is_empty() {
        let mut builder = Builder {
            key: ORPHAN_KEY.into(),
            items: Vec::new(),
            operations: &mut operations,
            running: &running,
            protection: &env.protection,
            block: None,
        };
        builder.push(
            LeftoverKind::Temp,
            "temp",
            "会话临时目录".into(),
            "这些会话已不在 Claude 的会话列表里，它们的草稿目录没人会再用。",
            format!("{}（{} 个会话）", env.temp_claude.display(), orphans.len()),
            (
                orphans.iter().map(|o| o.1).sum(),
                orphans.iter().map(|o| o.2).sum(),
            ),
            true,
            Operation {
                root: env.temp_claude.clone(),
                paths: orphans.into_iter().map(|o| o.0).collect(),
                slim: false,
            },
        );
        shared.push(SharedSpace {
            key: ORPHAN_KEY.into(),
            name: "已不在会话列表中的会话".into(),
            path: env.temp_claude.to_string_lossy().into_owned(),
            agents: vec![Agent::Claude],
            sessions: vec![],
            last_activity: 0,
            active: false,
            in_use: false,
            skipped: None,
            items: builder.items,
        });
    }

    let recommended_of = |p: &SharedSpace| -> u64 {
        p.items
            .iter()
            .filter(|i| i.recommended)
            .map(|i| i.bytes)
            .sum()
    };
    shared.retain(|p| !p.items.is_empty() || p.skipped.is_some());
    shared.sort_by_key(|p| {
        (
            std::cmp::Reverse(recommended_of(p)),
            std::cmp::Reverse(p.items.iter().map(|i| i.bytes).sum::<u64>()),
        )
    });
    // Old profiles and the incremental cache are inside a build folder already counted.
    let counted =
        |i: &&LeftoverItem| !matches!(i.kind, LeftoverKind::Stale | LeftoverKind::Incremental);
    let shared_total = shared
        .iter()
        .flat_map(|p| p.items.iter())
        .filter(counted)
        .map(|i| i.bytes)
        .sum();
    let recommended = shared
        .iter()
        .flat_map(|p| p.items.iter())
        .chain(cards.iter().flat_map(|c| c.items.iter()))
        .filter(|i| i.recommended)
        .map(|i| i.bytes)
        .sum();
    let own_total = cards.iter().map(|c| c.record_bytes + c.brain_bytes).sum();
    let mut agents: Vec<AgentTotal> = Vec::new();
    for c in &cards {
        let bytes = c.record_bytes + c.brain_bytes;
        match agents.iter_mut().find(|t| t.agent == c.agent) {
            Some(t) => {
                t.sessions += 1;
                t.bytes += bytes;
                t.image_bytes += c.image_bytes;
            }
            None => agents.push(AgentTotal {
                agent: c.agent,
                sessions: 1,
                bytes,
                image_bytes: c.image_bytes,
            }),
        }
    }
    let claude_drive = volume_root(&env.file_history);
    Scan {
        report: SpaceReport {
            shared,
            sessions: cards,
            shared_total,
            own_total,
            agents,
            recommended,
            disk_free: crate::space_analysis::low_space::space_of(&claude_drive)
                .map(|(_, free)| free),
            scanned_at: env.now,
            settings: settings.clone(),
        },
        operations,
    }
}

/// The drive a path is on (`C:\`), also for `\\?\` paths.
pub(super) fn volume_root(path: &Path) -> String {
    use std::path::Component;
    let mut root = String::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => {
                root.push_str(&part.as_os_str().to_string_lossy())
            }
            _ => break,
        }
    }
    if let Some(unc) = root.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    match root.strip_prefix(r"\\?\") {
        Some(rest) => rest.to_string(),
        None => root,
    }
}

/// The deepest folder every transcript is inside: deletion and rewriting stay within it.
fn common_root(files: &[PathBuf]) -> PathBuf {
    let mut root = match files.first().and_then(|f| f.parent()) {
        Some(parent) => parent.to_path_buf(),
        None => return PathBuf::new(),
    };
    for file in files {
        while !file.starts_with(&root) {
            match root.parent() {
                Some(parent) => root = parent.to_path_buf(),
                None => return PathBuf::new(),
            }
        }
    }
    root
}

static CACHE: Mutex<Option<(Instant, Arc<Scan>)>> = Mutex::new(None);

/// A fresh scan of the catalog, with the settings saved now.
pub fn run() -> Result<Arc<Scan>, String> {
    let (sessions, _, roots) = crate::sessions::commands::annotated_catalog()?;
    let scan = Arc::new(scan_with(
        &sessions,
        &super::settings::load(),
        &Env::system(&roots)?,
    ));
    super::image_cache::save();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((Instant::now(), scan.clone()));
    }
    Ok(scan)
}

/// The last scan when it is recent, else a new one.
pub fn cached(refresh: bool) -> Result<Arc<Scan>, String> {
    if !refresh {
        if let Ok(cache) = CACHE.lock() {
            if let Some((at, scan)) = cache.as_ref() {
                if at.elapsed() < CACHE_FOR {
                    return Ok(scan.clone());
                }
            }
        }
    }
    run()
}

pub fn invalidate() {
    if let Ok(mut cache) = CACHE.lock() {
        *cache = None;
    }
}

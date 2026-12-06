use super::model::LeftoverKind;
use super::scan::{norm, scan_with, why_skipped, Env, ORPHAN_KEY};
use super::settings::Settings;
use crate::sessions::catalog::tests_support::session;
use crate::sessions::model::{Agent, ProjectRef, Session};
use crate::space_analysis::protection::Protection;
use base64ct::Encoding;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const DAY: u64 = 86_400;
const NOW: u64 = 1_800_000_000;
const MB: usize = 1 << 20;
const TARGET: u64 = 12 * (1 << 20) + 10;

fn write(path: &Path, bytes: usize, at: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![b'x'; bytes]).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    env: Env,
}

fn machine() -> Machine {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let env = Env {
        now: NOW,
        temp_claude: root.join("temp").join("claude"),
        file_history: root.join("claude").join("file-history"),
        brain: root.join("antigravity").join("brain"),
        home: root.join("home"),
        protected: vec![root.join("claude"), root.join("codex"), root.join("temp")],
        running: Vec::new(),
        protection: Protection::default(),
    };
    Machine {
        _dir: dir,
        root,
        env,
    }
}

fn work(agent: Agent, id: &str, project: &Path, updated: u64) -> Session {
    let mut s = session(id);
    s.agent = agent;
    s.updated_at = updated;
    s.project = ProjectRef {
        key: project.to_string_lossy().into_owned(),
        name: project.file_name().unwrap().to_string_lossy().into_owned(),
        path: project.to_string_lossy().into_owned(),
        exists: true,
    };
    s
}

fn rust_project(root: &Path, built: u64) -> PathBuf {
    let project = root.join("projects").join("app");
    write(&project.join("Cargo.toml"), 10, built);
    write(&project.join("target").join("CACHEDIR.TAG"), 10, built);
    write(
        &project.join("target").join("debug").join("app.exe"),
        4 * MB,
        built,
    );
    write(
        &project
            .join("target")
            .join("debug")
            .join("incremental")
            .join("a.bin"),
        2 * MB,
        built,
    );
    write(
        &project.join("target").join("release").join("app.exe"),
        6 * MB,
        built - 30 * DAY,
    );
    project
}

fn shared<'a>(scan: &'a super::model::Scan, key: &str) -> &'a super::model::SharedSpace {
    scan.report
        .shared
        .iter()
        .find(|p| p.key == norm(Path::new(key)))
        .expect("shared card")
}

fn kinds(scan: &super::model::Scan, key: &str) -> Vec<(LeftoverKind, bool)> {
    scan.report
        .shared
        .iter()
        .find(|p| p.key == key)
        .map(|p| p.items.iter().map(|i| (i.kind, i.recommended)).collect())
        .unwrap_or_default()
}

fn key(path: &Path) -> String {
    norm(path)
}

#[test]
fn an_idle_project_gives_up_its_build_outputs() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let sessions = vec![work(Agent::Codex, "a", &project, NOW - 20 * DAY)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let found = kinds(&scan, &key(&project));
    assert_eq!(found, vec![(LeftoverKind::Build, true)]);
    let project_row = &scan.report.shared[0];
    assert!(!project_row.active);
    assert_eq!(scan.report.recommended, TARGET);
}

#[test]
fn a_project_in_use_keeps_its_build_but_drops_old_profiles() {
    let m = machine();
    let project = rust_project(&m.root, NOW - DAY);
    let sessions = vec![work(Agent::Claude, "a", &project, NOW - 20 * DAY)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let row = scan
        .report
        .shared
        .iter()
        .find(|p| p.key == key(&project))
        .unwrap();
    assert!(row.active, "the build was written yesterday");
    let build = row
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Build)
        .unwrap();
    assert!(!build.recommended);
    let stale = row
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Stale)
        .unwrap();
    assert!(stale.recommended);
    assert_eq!(stale.bytes, 6 * MB as u64);
    let incremental = row
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Incremental)
        .unwrap();
    assert!(
        !incremental.recommended,
        "a slower build may make an agent time out"
    );
    assert_eq!(incremental.bytes, 2 * MB as u64);
    assert!(stale.path.contains("release"));
    let operation = &scan.operations[&stale.id];
    assert_eq!(
        operation.paths,
        vec![project.join("target").join("release")]
    );
}

#[test]
fn a_project_in_use_gives_up_a_build_nobody_built_lately() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let sessions = vec![work(Agent::Claude, "a", &project, NOW - 7200)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let row = &scan.report.shared[0];
    assert!(row.active, "a session ran an hour ago");
    assert_eq!(
        kinds(&scan, &key(&project)),
        vec![(LeftoverKind::Build, true)]
    );
}

#[test]
fn dependencies_of_a_project_in_use_stay_however_old() {
    let m = machine();
    let project = m.root.join("projects").join("web");
    write(&project.join("package.json"), 10, NOW - 90 * DAY);
    write(
        &project.join("node_modules").join("a").join("index.js"),
        2 * MB,
        NOW - 90 * DAY,
    );
    let sessions = vec![work(Agent::Codex, "a", &project, NOW - 7200)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    assert_eq!(
        kinds(&scan, &key(&project)),
        vec![(LeftoverKind::Build, false)]
    );
}

#[test]
fn a_running_program_blocks_its_folder() {
    let mut m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    m.env.running = vec![project.join("target").join("debug").join("app.exe")];
    let sessions = vec![work(Agent::Codex, "a", &project, NOW - 20 * DAY)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let build = &scan.report.shared[0].items[0];
    assert!(build.blocked.as_deref().unwrap().contains("app.exe"));
    assert!(!build.recommended);
}

#[test]
fn home_drive_roots_and_agent_folders_are_not_looked_into() {
    let m = machine();
    fs::create_dir_all(m.root.join("home").join("code")).unwrap();
    fs::create_dir_all(m.root.join("codex").join("worktrees").join("x")).unwrap();
    assert_eq!(
        why_skipped(&m.root.join("home"), &m.env),
        Some("是用户主目录或它的上级")
    );
    assert_eq!(why_skipped(&m.root, &m.env), Some("是用户主目录或它的上级"));
    assert!(why_skipped(&m.root.join("codex").join("worktrees").join("x"), &m.env).is_some());
    assert!(why_skipped(&m.root.join("missing"), &m.env).is_some());
    assert!(why_skipped(Path::new(""), &m.env).is_some());
    assert_eq!(why_skipped(&m.root.join("home").join("code"), &m.env), None);
}

#[test]
fn a_nested_project_owns_its_own_build() {
    let m = machine();
    let outer = m.root.join("projects").join("mono");
    let inner = outer.join("web");
    write(&outer.join("package.json"), 10, NOW - 20 * DAY);
    write(&inner.join("package.json"), 10, NOW - 20 * DAY);
    write(
        &inner.join("node_modules").join("a").join("index.js"),
        2 * MB,
        NOW - 20 * DAY,
    );
    let sessions = vec![
        work(Agent::Codex, "a", &outer, NOW - 20 * DAY),
        work(Agent::Claude, "b", &inner, NOW - 20 * DAY),
    ];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    assert!(
        kinds(&scan, &key(&outer)).is_empty(),
        "the outer project lists nothing of the inner one"
    );
    assert_eq!(
        kinds(&scan, &key(&inner)),
        vec![(LeftoverKind::Build, true)]
    );
}

#[test]
fn old_sessions_give_up_scratch_folders_and_checkpoints() {
    let m = machine();
    let project = m.root.join("projects").join("notes");
    fs::create_dir_all(&project).unwrap();
    let old = "11111111-2222-3333-4444-555555555555";
    let fresh = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let lost = "99999999-8888-7777-6666-555555555555";
    for id in [old, fresh, lost] {
        write(
            &m.env
                .temp_claude
                .join("D--notes")
                .join(id)
                .join("scratchpad")
                .join("a.txt"),
            2 * MB,
            NOW - 40 * DAY,
        );
    }
    write(
        &m.env.file_history.join(old).join("f@v1"),
        3 * MB,
        NOW - 40 * DAY,
    );
    write(&m.env.file_history.join(fresh).join("f@v1"), 3 * MB, NOW);
    let mut sessions = vec![
        work(Agent::Claude, old, &project, NOW - 40 * DAY),
        work(Agent::Claude, fresh, &project, NOW - 7200),
    ];
    sessions[0].native_id = old.into();
    sessions[1].native_id = fresh.into();
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let row = session_card(&scan, old);
    let temp = row
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Temp)
        .unwrap();
    assert_eq!(temp.bytes, 2 * MB as u64, "only the old session's folder");
    assert!(temp.recommended);
    let checkpoints = row
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Checkpoints)
        .unwrap();
    assert_eq!(checkpoints.bytes, 3 * MB as u64);
    let young = session_card(&scan, fresh);
    assert!(
        young.items.iter().all(|i| !i.recommended),
        "a recent session keeps its own"
    );
    let orphan = scan
        .report
        .shared
        .iter()
        .find(|p| p.key == ORPHAN_KEY)
        .unwrap();
    assert_eq!(
        orphan.items[0].bytes,
        2 * MB as u64,
        "a folder no session lists"
    );
}

#[test]
fn screenshots_are_offered_only_when_slimming_is_on() {
    let m = machine();
    let project = m.root.join("projects").join("ui");
    fs::create_dir_all(&project).unwrap();
    let transcript = m.root.join("codex").join("sessions").join("rollout.jsonl");
    let picture = image::ImageBuffer::from_fn(3000, 2000, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8])
    });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let image = format!(
        r#"{{"u":"data:image/png;base64,{}"}}"#,
        base64ct::Base64::encode_string(&png)
    );
    write(&transcript, 0, NOW - 40 * DAY);
    fs::write(&transcript, format!("{image}\n")).unwrap();
    let mut s = work(Agent::Codex, "a", &project, NOW - 40 * DAY);
    s.path = transcript.to_string_lossy().into_owned();
    let off = scan_with(std::slice::from_ref(&s), &Settings::default(), &m.env);
    assert!(session_card(&off, "a").items.iter().all(|i| !i.recommended));
    let on = Settings {
        slim: true,
        ..Settings::default()
    };
    let scan = scan_with(&[s], &on, &m.env);
    let card = session_card(&scan, "a");
    assert_eq!(
        card.items
            .iter()
            .map(|i| (i.kind, i.recommended))
            .collect::<Vec<_>>(),
        vec![(LeftoverKind::Images, true)]
    );
    let item = &card.items[0];
    assert!(scan.operations[&item.id].slim);
}

#[test]
fn other_agents_are_left_to_their_own_pages() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let sessions = vec![work(Agent::Kimi, "a", &project, NOW - 20 * DAY)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    assert!(scan.report.shared.is_empty());
}

#[test]
fn cleaning_deletes_inside_the_root_and_reports_what_was_freed() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let sessions = vec![work(Agent::Codex, "a", &project, NOW - 20 * DAY)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let ids: Vec<String> = scan.report.shared[0]
        .items
        .iter()
        .map(|i| i.id.clone())
        .collect();
    let bytes = scan.report.shared[0]
        .items
        .iter()
        .map(|i| (i.id.clone(), i.bytes))
        .collect();
    let items = super::clean::verify(&scan, &ids, &bytes).unwrap();
    let job = super::clean::run_items(items, &|_| {});
    assert_eq!(job.state, "completed");
    assert_eq!(job.freed, TARGET);
    assert!(!project.join("target").exists());
    assert!(project.join("Cargo.toml").exists());
}

/// Live: slims a copy of a real transcript and checks every line.
/// `STACKER_SLIM_SAMPLE=<path> cargo test --lib live_slim_copy -- --ignored --nocapture`
#[test]
#[ignore]
fn live_slim_copy() {
    let sample =
        PathBuf::from(std::env::var("STACKER_SLIM_SAMPLE").expect("set STACKER_SLIM_SAMPLE"));
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(sample.file_name().unwrap());
    fs::copy(&sample, &copy).unwrap();
    let before = fs::read(&copy).unwrap();
    let started = std::time::Instant::now();
    let saving = super::slim::slim_file(&copy).unwrap();
    let after = fs::read(&copy).unwrap();
    let old: Vec<&[u8]> = before.split(|b| *b == b'\n').collect();
    let new: Vec<&[u8]> = after.split(|b| *b == b'\n').collect();
    assert_eq!(old.len(), new.len(), "same number of lines");
    let mut changed = 0;
    for (a, b) in old.iter().zip(&new) {
        if a == b {
            continue;
        }
        changed += 1;
        serde_json::from_slice::<serde_json::Value>(b).expect("a changed line is still JSON");
    }
    println!(
        "{}: {:.0} MB -> {:.0} MB, {} images in {} lines, {:?}",
        sample.display(),
        before.len() as f64 / 1048576.0,
        after.len() as f64 / 1048576.0,
        saving.images,
        changed,
        started.elapsed()
    );
    assert_eq!(before.len() - after.len(), saving.bytes as usize);
}

#[test]
fn a_build_folder_counts_once_with_its_parts() {
    let m = machine();
    let project = rust_project(&m.root, NOW - DAY);
    let sessions = vec![work(Agent::Claude, "a", &project, NOW - 7200)];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    assert_eq!(
        scan.report.shared_total, TARGET,
        "the parts are not added again"
    );
    let ids: Vec<String> = scan.report.shared[0]
        .items
        .iter()
        .map(|i| i.id.clone())
        .collect();
    let preview = super::clean::preview_with(&scan, ids).unwrap();
    assert_eq!(preview.items.len(), 1, "the whole folder covers its parts");
    assert_eq!(preview.bytes, TARGET);
}

#[test]
fn a_project_used_by_two_sessions_is_one_card_naming_both() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let a = work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY);
    let b = work(Agent::Codex, "codex:b", &project, NOW - 30 * DAY);
    let scan = scan_with(&[a, b], &Settings::default(), &m.env);
    let card = shared(&scan, &project.to_string_lossy());
    assert_eq!(
        card.sessions,
        vec!["claude:a".to_string(), "codex:b".to_string()]
    );
    assert_eq!(scan.report.shared.len(), 1);
    assert_eq!(
        scan.report.shared_total,
        card.items
            .iter()
            .filter(|i| !matches!(i.kind, LeftoverKind::Stale | LeftoverKind::Incremental))
            .map(|i| i.bytes)
            .sum::<u64>()
    );
}

#[test]
fn a_session_at_work_blocks_its_projects_items() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let busy = work(Agent::Claude, "claude:busy", &project, NOW - 60);
    let scan = scan_with(&[busy], &Settings::default(), &m.env);
    let card = shared(&scan, &project.to_string_lossy());
    assert!(card.in_use);
    assert!(card.items.iter().all(|i| i.blocked.as_deref()
        == Some(super::scan::BLOCK_PROJECT_IN_USE)
        && !i.recommended));
}

#[test]
fn a_protected_build_folder_is_listed_locked() {
    let mut m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    m.env.protection = crate::space_analysis::protection::Protection::from_list(
        &crate::space_analysis::protection::ProtectionList {
            rules: vec![crate::space_analysis::protection::Rule {
                kind: crate::space_analysis::protection::RuleKind::Path,
                value: project.join("target").to_string_lossy().into_owned(),
                note: None,
                added_at: 0,
            }],
        },
    );
    let scan = scan_with(
        &[work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY)],
        &Settings::default(),
        &m.env,
    );
    let target = shared(&scan, &project.to_string_lossy())
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Build)
        .unwrap();
    assert_eq!(
        target.blocked.as_deref(),
        Some(crate::space_analysis::protection::REASON_PROTECTED)
    );
    assert!(!target.recommended);
}

#[test]
fn only_releases_older_than_the_newest_three_are_offered_and_never_ticked() {
    let m = machine();
    let project = m.root.join("projects").join("shipper");
    write(&project.join("package.json"), 10, NOW - 20 * DAY);
    for v in ["v0.1.0", "v0.2.0", "v0.3.0", "v0.4.0", "v0.5.0"] {
        write(
            &project.join("release").join(v).join("setup.exe"),
            2 * MB,
            NOW - 20 * DAY,
        );
    }
    let scan = scan_with(
        &[work(Agent::Codex, "codex:s", &project, NOW - 20 * DAY)],
        &Settings::default(),
        &m.env,
    );
    let releases: Vec<&str> = shared(&scan, &project.to_string_lossy())
        .items
        .iter()
        .filter(|i| i.kind == LeftoverKind::Releases)
        .map(|i| i.path.rsplit(['\\', '/']).next().unwrap())
        .collect();
    let mut sorted = releases.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["v0.1.0", "v0.2.0"]);
    assert!(shared(&scan, &project.to_string_lossy())
        .items
        .iter()
        .filter(|i| i.kind == LeftoverKind::Releases)
        .all(|i| !i.recommended));
}

#[test]
fn a_release_folder_without_a_version_is_never_offered() {
    let m = machine();
    let project = m.root.join("projects").join("shipper2");
    write(&project.join("package.json"), 10, NOW - 20 * DAY);
    for v in ["v0.1.0", "v0.2.0", "v0.3.0", "v0.4.0", "v0.5.0", "nightly"] {
        write(
            &project.join("release").join(v).join("setup.exe"),
            2 * MB,
            NOW - 20 * DAY,
        );
    }
    let scan = scan_with(
        &[work(Agent::Codex, "codex:s", &project, NOW - 20 * DAY)],
        &Settings::default(),
        &m.env,
    );
    let offered: Vec<String> = shared(&scan, &project.to_string_lossy())
        .items
        .iter()
        .filter(|i| i.kind == LeftoverKind::Releases)
        .map(|i| i.path.rsplit(['\\', '/']).next().unwrap().to_string())
        .collect();
    assert!(!offered.contains(&"nightly".to_string()), "{offered:?}");
}

// Windows paths in the fixture.
#[cfg(windows)]
#[test]
fn a_volume_root_is_read_from_the_path_prefix() {
    assert_eq!(
        super::scan::volume_root(Path::new(r"C:\Users\x\file-history")),
        r"C:\"
    );
    assert_eq!(
        super::scan::volume_root(Path::new(r"\\?\D:\data\x")),
        r"D:\"
    );
    assert_eq!(
        super::scan::volume_root(Path::new(r"\\?\UNC\srv\share\a\b")),
        r"\\srv\share\"
    );
    assert_eq!(
        super::scan::volume_root(Path::new(r"\\srv\share")),
        r"\\srv\share\"
    );
}

fn session_card<'a>(scan: &'a super::model::Scan, id: &str) -> &'a super::model::SessionSpace {
    scan.report
        .sessions
        .iter()
        .find(|s| s.id == id)
        .expect("session card")
}

#[test]
fn a_claude_session_owns_its_record_temp_and_checkpoints() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 40 * DAY);
    let transcript = m
        .root
        .join("claude")
        .join("projects")
        .join("p")
        .join("aaaaaaaa-0000-0000-0000-000000000001.jsonl");
    write(&transcript, 3 * MB, NOW - 40 * DAY);
    let mut s = work(
        Agent::Claude,
        "claude:aaaaaaaa-0000-0000-0000-000000000001",
        &project,
        NOW - 40 * DAY,
    );
    s.native_id = "aaaaaaaa-0000-0000-0000-000000000001".into();
    s.path = transcript.to_string_lossy().into_owned();
    s.bytes = 3 * MB as u64;
    write(
        &m.env.temp_claude.join("p").join(&s.native_id).join("x.bin"),
        2 * MB,
        NOW - 40 * DAY,
    );
    write(
        &m.env.file_history.join(&s.native_id).join("snap"),
        2 * MB,
        NOW - 40 * DAY,
    );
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
    let db = m
        .root
        .join("antigravity")
        .join("conversations")
        .join("g1.db");
    write(&db, 2 * MB, NOW - 40 * DAY);
    write(
        &m.env.brain.join("g1").join("scratch").join("a.txt"),
        2 * MB,
        NOW - 40 * DAY,
    );
    let mut s = work(
        Agent::Antigravity,
        "antigravity:g1",
        &m.root.join("nowhere"),
        NOW - 40 * DAY,
    );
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
    let codex = scan
        .report
        .agents
        .iter()
        .find(|t| t.agent == Agent::Codex)
        .unwrap();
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

#[test]
fn a_session_at_work_blocks_its_own_items() {
    let m = machine();
    let project = rust_project(&m.root, NOW);
    let mut s = work(
        Agent::Claude,
        "claude:aaaaaaaa-0000-0000-0000-000000000002",
        &project,
        NOW - 30,
    );
    s.native_id = "aaaaaaaa-0000-0000-0000-000000000002".into();
    write(
        &m.env.file_history.join(&s.native_id).join("snap"),
        2 * MB,
        NOW - 30,
    );
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    let card = session_card(&scan, "claude:aaaaaaaa-0000-0000-0000-000000000002");
    assert!(!card.items.is_empty());
    assert!(card
        .items
        .iter()
        .all(|i| i.blocked.is_some() && !i.recommended));
}

#[test]
fn an_id_that_climbs_out_of_the_data_folder_gets_no_checkpoints() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 40 * DAY);
    write(&m.env.file_history.join("keep.bin"), 2 * MB, NOW - 40 * DAY);
    let mut s = work(Agent::Claude, "claude:evil", &project, NOW - 40 * DAY);
    s.native_id = "..".into();
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    assert!(session_card(&scan, "claude:evil").items.is_empty());
}

#[test]
fn an_automation_sessions_scratch_folder_is_still_an_orphan() {
    let m = machine();
    let project = rust_project(&m.root, NOW - 40 * DAY);
    let id = "77777777-2222-3333-4444-555555555555";
    write(
        &m.env.temp_claude.join("p").join(id).join("a.txt"),
        2 * MB,
        NOW - 40 * DAY,
    );
    let mut s = work(Agent::Claude, "claude:auto", &project, NOW - 40 * DAY);
    s.native_id = id.into();
    s.client = crate::sessions::model::ClientTag::Automation;
    let scan = scan_with(&[s], &Settings::default(), &m.env);
    let orphan = scan
        .report
        .shared
        .iter()
        .find(|p| p.key == ORPHAN_KEY)
        .unwrap();
    assert_eq!(orphan.items[0].bytes, 2 * MB as u64);
}

#[test]
fn an_item_protected_after_the_preview_is_not_deleted() {
    use crate::space_analysis::protection::{ProtectionList, Rule, RuleKind, REASON_PROTECTED};
    let m = machine();
    let project = rust_project(&m.root, NOW - 20 * DAY);
    let scan = scan_with(
        &[work(Agent::Claude, "claude:a", &project, NOW - 20 * DAY)],
        &Settings::default(),
        &m.env,
    );
    let item = shared(&scan, &project.to_string_lossy())
        .items
        .iter()
        .find(|i| i.kind == LeftoverKind::Build)
        .unwrap()
        .clone();
    let op = scan.operations.get(&item.id).unwrap().clone();
    let target = op.paths[0].clone();
    let protection = Protection::from_list(&ProtectionList {
        rules: vec![Rule {
            kind: RuleKind::Path,
            value: target.to_string_lossy().into_owned(),
            note: None,
            added_at: 0,
        }],
    });
    let job = super::clean::run_items_with(vec![(item, op)], &protection, &|_| {});
    assert!(target.exists());
    assert_eq!(job.items[0].status, "failed");
    assert_eq!(job.items[0].detail, REASON_PROTECTED);
}

#[test]
fn image_sizes_of_a_compressed_record_never_exceed_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let zst = dir.path().join("r.jsonl.zst");
    fs::write(&zst, zstd::encode_all(&b"x"[..], 3).unwrap()).unwrap();
    let size = fs::metadata(&zst).unwrap().len();
    assert_eq!(super::scan::on_disk(&zst, 4_000_000, 8_000), (size, size));
    let plain = dir.path().join("r.jsonl");
    fs::write(&plain, "x").unwrap();
    assert_eq!(
        super::scan::on_disk(&plain, 4_000_000, 8_000),
        (4_000_000, 8_000)
    );
    fs::write(&zst, vec![0u8; 1000]).unwrap();
    assert_eq!(super::scan::on_disk(&zst, 400, 40), (300, 30));
}

#[test]
fn a_session_at_work_in_an_outer_project_blocks_the_nested_one() {
    let m = machine();
    let outer = m.root.join("projects").join("mono");
    let inner = outer.join("web");
    write(&outer.join("package.json"), 10, NOW - 20 * DAY);
    write(&inner.join("package.json"), 10, NOW - 20 * DAY);
    write(
        &inner.join("node_modules").join("a").join("index.js"),
        2 * MB,
        NOW - 20 * DAY,
    );
    let sessions = vec![
        work(Agent::Codex, "a", &outer, NOW - 60),
        work(Agent::Claude, "b", &inner, NOW - 20 * DAY),
    ];
    let scan = scan_with(&sessions, &Settings::default(), &m.env);
    let card = shared(&scan, &inner.to_string_lossy());
    assert!(card.in_use);
    assert!(!card.items.is_empty());
    assert!(card.items.iter().all(|i| {
        i.blocked.as_deref() == Some(super::scan::BLOCK_PROJECT_IN_USE) && !i.recommended
    }));
}

#[test]
fn the_desktop_and_downloads_themselves_are_not_projects() {
    let m = machine();
    let home = m.root.join("home");
    write(&home.join("Desktop").join("package.json"), 10, NOW);
    write(&home.join("Downloads").join("package.json"), 10, NOW);
    write(
        &home.join("Desktop").join("real").join("package.json"),
        10,
        NOW,
    );
    assert_eq!(
        why_skipped(&home.join("Desktop"), &m.env),
        Some("是桌面或下载文件夹")
    );
    assert_eq!(
        why_skipped(&home.join("Downloads"), &m.env),
        Some("是桌面或下载文件夹")
    );
    assert_eq!(
        why_skipped(&home.join("Desktop").join("real"), &m.env),
        None
    );
    let stray = super::links::project_of(&home.join("Downloads").join("setup.exe"), &m.env);
    assert_eq!(stray, None);
}

#[test]
fn only_one_cleaning_runs_at_a_time() {
    let first = super::clean::take_turn().expect("nothing else is cleaning");
    assert!(super::clean::take_turn().is_none());
    drop(first);
    assert!(super::clean::take_turn().is_some());
}

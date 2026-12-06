//! What the user told Stacker never to clean: folders and files by path, and whole cache
//! categories. Every deleting path of the disk cleanup checks it right before it deletes.
//! A list that cannot be read stops the cleanup; it is never taken for an empty one.

use super::file_removal::normalized;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static IO_LOCK: Mutex<()> = Mutex::new(());
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const REASON_PROTECTED: &str = "spaceAnalysis.cleanup.reason.protected";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleKind {
    Path,
    Category,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub kind: RuleKind,
    /// A path as the user picked it, or a known cache id such as `cargo`.
    pub value: String,
    #[serde(default)]
    pub note: Option<String>,
    /// Unix seconds.
    #[serde(default)]
    pub added_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionList {
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[cfg(test)]
fn file() -> PathBuf {
    std::env::temp_dir()
        .join(format!("stacker-test-{}", std::process::id()))
        .join("space-protection.json")
}

#[cfg(not(test))]
fn file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stacker")
        .join("space-protection.json")
}

pub fn load_from(path: &Path) -> Result<ProtectionList, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| format!("E_PROTECTION_DAMAGED: {error}"))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ProtectionList::default()),
        Err(error) => Err(format!("E_PROTECTION_UNREADABLE: {error}")),
    }
}

pub fn save_to(path: &Path, list: &ProtectionList) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(e.to_string());
    }
    Ok(())
}

pub fn load() -> Result<ProtectionList, String> {
    load_from(&file())
}

/// The list as places: categories turned into every location their cache may have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    places: Vec<String>,
}

impl Protection {
    fn push_place(places: &mut Vec<String>, path: &Path) {
        let place = normalized(path);
        // A network rule is compared as written: resolving it can stall for a long time on an
        // offline share, and this runs on every check.
        let is_unc = place.starts_with(r"\\");
        places.push(place);
        if is_unc {
            return;
        }
        if let Ok(real) = std::fs::canonicalize(path) {
            places.push(normalized(&real));
        }
    }

    pub fn from_list(list: &ProtectionList) -> Self {
        let mut places = Vec::new();
        for rule in &list.rules {
            match rule.kind {
                RuleKind::Path => Self::push_place(&mut places, Path::new(&rule.value)),
                RuleKind::Category => {
                    for path in super::known::category_paths(&rule.value) {
                        Self::push_place(&mut places, &path);
                    }
                }
            }
        }
        places.retain(|place| !place.is_empty());
        places.sort();
        places.dedup();
        Self { places }
    }

    /// Whether deleting `path` would touch something protected: it is a protected place,
    /// lies inside one, or holds one. Links are followed too, so a junction cannot lead a
    /// cleanup into a protected folder.
    pub fn is_protected(&self, path: &Path) -> bool {
        if self.places.is_empty() {
            return false;
        }
        let hit = |p: &str| {
            self.places.iter().any(|place| {
                p == place
                    || p.starts_with(&format!("{place}\\"))
                    || place.starts_with(&format!("{p}\\"))
            })
        };
        hit(&normalized(path))
            || std::fs::canonicalize(path).is_ok_and(|real| hit(&normalized(&real)))
    }
}

/// The list as it is on disk now, as places.
pub fn current() -> Result<Protection, String> {
    load().map(|list| Protection::from_list(&list))
}

fn same_rule(rule: &Rule, kind: RuleKind, value: &str) -> bool {
    rule.kind == kind
        && match kind {
            RuleKind::Path => normalized(Path::new(&rule.value)) == normalized(Path::new(value)),
            RuleKind::Category => rule.value == value,
        }
}

pub fn with_rule(mut list: ProtectionList, rule: Rule) -> ProtectionList {
    if !list
        .rules
        .iter()
        .any(|r| same_rule(r, rule.kind, &rule.value))
    {
        list.rules.push(rule);
    }
    list
}

pub fn without_rule(mut list: ProtectionList, kind: RuleKind, value: &str) -> ProtectionList {
    list.rules.retain(|r| !same_rule(r, kind, value));
    list
}

pub fn check_rule(kind: RuleKind, value: &str) -> Result<(), String> {
    match kind {
        RuleKind::Path if value.trim().is_empty() => Err("E_REQUEST".into()),
        RuleKind::Category
            if !super::known::protectable_categories()
                .iter()
                .any(|(id, _)| id == value) =>
        {
            Err("E_REQUEST".into())
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    pub kind: RuleKind,
    pub value: String,
    pub note: Option<String>,
    pub added_at: u64,
    /// A path rule whose folder or file is no longer there.
    pub missing: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryView {
    pub id: String,
    pub name_key: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionView {
    pub rules: Vec<RuleView>,
    pub categories: Vec<CategoryView>,
}

fn view(list: &ProtectionList) -> ProtectionView {
    ProtectionView {
        rules: list
            .rules
            .iter()
            .map(|rule| RuleView {
                kind: rule.kind,
                value: rule.value.clone(),
                note: rule.note.clone(),
                added_at: rule.added_at,
                missing: rule.kind == RuleKind::Path && !Path::new(&rule.value).exists(),
            })
            .collect(),
        categories: super::known::protectable_categories()
            .into_iter()
            .map(|(id, name_key)| CategoryView { id, name_key })
            .collect(),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn space_protection_list() -> Result<ProtectionView, String> {
    blocking(|| load().map(|list| view(&list))).await
}

fn add_rule_to(path: &Path, rule: Rule) -> Result<ProtectionList, String> {
    let _guard = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // A damaged list stops here instead of being replaced by a new, shorter one.
    let list = with_rule(load_from(path)?, rule);
    save_to(path, &list)?;
    Ok(list)
}

fn remove_rule_from(path: &Path, kind: RuleKind, value: &str) -> Result<ProtectionList, String> {
    let _guard = IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let list = without_rule(load_from(path)?, kind, value);
    save_to(path, &list)?;
    Ok(list)
}

#[tauri::command]
pub async fn space_protection_add(
    kind: RuleKind,
    value: String,
    note: Option<String>,
) -> Result<ProtectionView, String> {
    blocking(move || {
        check_rule(kind, &value)?;
        let rule = Rule {
            kind,
            value,
            note: note.filter(|n| !n.trim().is_empty()),
            added_at: crate::sessions::now(),
        };
        let list = add_rule_to(&file(), rule)?;
        Ok(view(&list))
    })
    .await
}

#[tauri::command]
pub async fn space_protection_remove(
    kind: RuleKind,
    value: String,
) -> Result<ProtectionView, String> {
    blocking(move || {
        let list = remove_rule_from(&file(), kind, &value)?;
        Ok(view(&list))
    })
    .await
}

/// Which of these paths the list protects; an error when the list cannot be read, so the
/// page locks every cleanup instead of offering everything.
#[tauri::command]
pub async fn space_protection_marks(paths: Vec<String>) -> Result<Vec<bool>, String> {
    blocking(move || {
        let protection = current()?;
        Ok(paths
            .iter()
            .map(|p| protection.is_protected(Path::new(p)))
            .collect())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn list(rules: Vec<Rule>) -> ProtectionList {
        ProtectionList { rules }
    }

    fn path_rule(value: &str) -> Rule {
        Rule {
            kind: RuleKind::Path,
            value: value.into(),
            note: None,
            added_at: 0,
        }
    }

    #[test]
    fn a_path_protects_itself_and_what_is_inside_case_insensitively() {
        let p = Protection::from_list(&list(vec![path_rule(r"D:\Work\Legacy")]));
        assert!(p.is_protected(Path::new(r"d:\work\legacy")));
        assert!(p.is_protected(Path::new(r"D:\Work\Legacy\node_modules")));
        assert!(!p.is_protected(Path::new(r"D:\Work\LegacyOther")));
        assert!(!p.is_protected(Path::new(r"D:\Work\Other")));
    }

    #[test]
    fn a_folder_that_contains_a_protected_path_is_protected() {
        let p = Protection::from_list(&list(vec![path_rule(r"D:\app\node_modules\foo")]));
        assert!(p.is_protected(Path::new(r"D:\app\node_modules")));
        assert!(p.is_protected(Path::new(r"D:\app")));
        assert!(!p.is_protected(Path::new(r"D:\app\target")));
    }

    #[test]
    fn a_category_protects_every_place_its_cache_may_live() {
        let rule = Rule {
            kind: RuleKind::Category,
            value: "cargo".into(),
            note: None,
            added_at: 0,
        };
        let p = Protection::from_list(&list(vec![rule]));
        let places = crate::space_analysis::known::category_paths("cargo");
        assert!(!places.is_empty());
        for place in places {
            assert!(p.is_protected(&place), "{place:?}");
        }
    }

    #[test]
    fn an_unknown_category_protects_nothing() {
        let rule = Rule {
            kind: RuleKind::Category,
            value: "nope".into(),
            note: None,
            added_at: 0,
        };
        let p = Protection::from_list(&list(vec![rule]));
        assert!(!p.is_protected(Path::new(r"C:\anything")));
    }

    #[test]
    fn a_missing_file_is_an_empty_list() {
        let temp = tempfile::tempdir().unwrap();
        let loaded = load_from(&temp.path().join("space-protection.json")).unwrap();
        assert!(loaded.rules.is_empty());
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_list() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("space-protection.json");
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(load_from(&file).is_err());
    }

    #[test]
    fn saving_then_loading_round_trips() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sub").join("space-protection.json");
        let saved = list(vec![path_rule(r"D:\keep")]);
        save_to(&file, &saved).unwrap();
        assert_eq!(load_from(&file).unwrap(), saved);
        assert!(!file.with_extension("json.tmp").exists());
    }

    #[test]
    fn adding_the_same_rule_twice_keeps_one() {
        let once = with_rule(ProtectionList::default(), path_rule(r"D:\keep"));
        let twice = with_rule(once.clone(), path_rule(r"d:\KEEP\"));
        assert_eq!(twice.rules.len(), 1);
    }

    #[test]
    fn removing_a_rule_matches_its_path_however_it_is_written() {
        let list = with_rule(ProtectionList::default(), path_rule(r"D:\keep"));
        let list = without_rule(list, RuleKind::Path, r"d:\Keep\");
        assert!(list.rules.is_empty());
    }

    #[test]
    fn an_unknown_category_cannot_be_added() {
        assert!(check_rule(RuleKind::Category, "nope").is_err());
        assert!(check_rule(RuleKind::Category, "cargo").is_ok());
        assert!(check_rule(RuleKind::Path, "").is_err());
    }

    #[test]
    fn an_empty_protection_protects_nothing() {
        assert!(!Protection::default().is_protected(&PathBuf::from(r"C:\x")));
    }

    #[test]
    fn a_unc_rule_is_kept_lexically_and_not_resolved() {
        let started = std::time::Instant::now();
        let p = Protection::from_list(&list(vec![path_rule(
            r"\\stacker-offline-host.invalid\share\keep",
        )]));
        // Lexical match only; resolving an unreachable share would take seconds.
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(p.is_protected(&PathBuf::from(
            r"\\stacker-offline-host.invalid\share\keep\a.txt"
        )));
        assert!(!p.is_protected(&PathBuf::from(
            r"\\stacker-offline-host.invalid\share\other"
        )));
    }

    #[test]
    fn concurrent_adds_do_not_drop_rules_or_fail() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("space-protection.json");
        std::thread::scope(|s| {
            for i in 0..10 {
                let file = file.clone();
                s.spawn(move || {
                    add_rule_to(&file, path_rule(&format!(r"D:\keep\dir-{i}"))).unwrap();
                });
            }
        });
        let loaded = load_from(&file).unwrap();
        assert_eq!(loaded.rules.len(), 10);
    }

    #[cfg(windows)]
    #[test]
    fn junction_rule_protects_its_real_target_path() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real-target");
        let link = temp.path().join("junction-alias");
        std::fs::create_dir_all(&real).unwrap();
        let status = std::process::Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &real.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");

        let p = Protection::from_list(&list(vec![path_rule(&link.to_string_lossy())]));
        assert!(p.is_protected(&real));
        assert!(p.is_protected(&real.join("nested.txt")));
    }
}

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// One account bound to one host of one repository. Git's own config is what takes effect;
/// this record only lets Stacker list the binding and undo exactly what it wrote.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GitBinding {
    pub id: String,
    /// The main repository folder, forward slashes, shared by all its worktrees.
    pub repo: String,
    pub protocol: String,
    pub host: String,
    pub platform: String,
    pub account: String,
    /// The commit identity this binding wrote, if it is the one holding it.
    #[serde(default)]
    pub identity: Option<Identity>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Default)]
struct BindingsFile {
    bindings: Vec<GitBinding>,
}

pub fn default_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stacker")
        .join("git-bindings.json")
}

pub fn load(path: &Path) -> Vec<GitBinding> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<BindingsFile>(&text).ok())
        .unwrap_or_default()
        .bindings
}

pub fn save(path: &Path, list: &[GitBinding]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&BindingsFile {
        bindings: list.to_vec(),
    })
    .map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// Windows and macOS file systems ignore case by default.
pub fn same_repo(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn new_id() -> String {
    format!(
        "b{}",
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str) -> GitBinding {
        GitBinding {
            id: id.into(),
            repo: "D:/Projects/中文 项目".into(),
            protocol: "https".into(),
            host: "github.com".into(),
            platform: "github".into(),
            account: "byteswalk".into(),
            identity: Some(Identity {
                name: "byteswalk".into(),
                email: "b@users.noreply.github.com".into(),
            }),
            created_at: "2026-12-07T10:00:00+08:00".into(),
        }
    }

    #[test]
    fn bindings_survive_a_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("git-bindings.json");
        assert!(load(&path).is_empty());
        save(&path, &[sample("a"), sample("b")]).unwrap();
        assert_eq!(load(&path), vec![sample("a"), sample("b")]);
    }

    #[test]
    fn a_broken_file_reads_as_no_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("git-bindings.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(load(&path).is_empty());
    }

    #[test]
    fn repository_paths_compare_without_case() {
        assert!(same_repo("D:/Projects/Stacker", "d:/projects/stacker"));
        assert!(!same_repo("D:/Projects/a", "D:/Projects/b"));
    }
}

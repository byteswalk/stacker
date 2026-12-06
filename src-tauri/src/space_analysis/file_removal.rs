//! Large and duplicate files the user picks, moved to the Recycle Bin.
//!
//! These are the user's own files, not caches Stacker recognises, so the cleanup plans (which
//! prove a folder is a known artifact before touching it) do not apply. What applies instead:
//! the files go to the Recycle Bin, where a mistake can be undone; nothing under Windows or
//! a program's install folder is touched, since a duplicate there is usually a file Windows
//! or the program needs in both places; and each file must still be the one the scan saw.

use super::model::{CleanupItemState, CleanupTaskState};
use super::protection::Protection;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// On the user's protection list.
const USER_PROTECTED: &str = "userProtected";
/// The protection list could not be read, so nothing was removed.
const PROTECTION_UNREADABLE: &str = "protectionUnreadable";

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileToRemove {
    pub path: String,
    /// The size the scan saw; a file that has changed since is left alone.
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalFailure {
    pub path: String,
    /// `protected`, `changed`, `missing`, or the Recycle Bin's own refusal.
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalResult {
    pub removed: usize,
    pub released_bytes: u64,
    pub failures: Vec<RemovalFailure>,
}

pub(crate) fn system_roots() -> Vec<PathBuf> {
    [
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
    ]
    .iter()
    .filter_map(std::env::var_os)
    .map(PathBuf::from)
    .chain(crate::platform::system_roots())
    .collect()
}

/// Lower-case, backslash-separated, without a `\\?\` prefix and with `.` and `..` folded
/// away, so the same place always compares the same however it was written.
pub(crate) fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_string(),
        },
        None => text,
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('\\') {
        match part {
            // Leading empty parts keep a `\\server` or a root `\` intact.
            "" if parts.iter().all(|p| p.is_empty()) => parts.push(part),
            "" | "." => {}
            ".." => {
                if parts
                    .last()
                    .is_some_and(|p| !p.is_empty() && !p.ends_with(':'))
                {
                    parts.pop();
                }
            }
            _ => parts.push(part),
        }
    }
    parts.join("\\").trim_end_matches('\\').to_lowercase()
}

/// Whether the place a path really leads to, once links in it are followed, is protected:
/// a junction in a parent folder can point an innocent-looking path into Windows.
fn really_protected(path: &Path, roots: &[PathBuf]) -> bool {
    std::fs::canonicalize(path).is_ok_and(|real| is_protected_with(&real, roots))
}

/// Under Windows, a program's install folder, or a volume's own bookkeeping folders.
pub fn is_protected_with(path: &Path, roots: &[PathBuf]) -> bool {
    let p = normalized(path);
    let under = |root: &str| p == root || p.starts_with(&format!("{root}\\"));
    roots.iter().any(|root| under(&normalized(root)))
        || p.contains("\\$recycle.bin\\")
        || p.contains("\\system volume information\\")
}

/// Which of these paths may be offered for removal at all.
#[tauri::command]
pub fn space_protected_paths(paths: Vec<String>) -> Vec<bool> {
    let roots = system_roots();
    paths
        .iter()
        .map(|path| is_protected_with(Path::new(path), &roots))
        .collect()
}

fn recycle(path: &Path) -> Result<(), String> {
    crate::python_env::recycle(path)
}

fn remove_one(
    file: &FileToRemove,
    roots: &[PathBuf],
    protection: &Protection,
    permanent: bool,
) -> Result<u64, RemovalFailure> {
    let path = Path::new(&file.path);
    let fail = |reason: &str| RemovalFailure {
        path: file.path.clone(),
        reason: reason.to_string(),
    };
    if is_protected_with(path, roots) || really_protected(path, roots) {
        return Err(fail("protected"));
    }
    if protection.is_protected(path) {
        return Err(fail(USER_PROTECTED));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| fail("missing"))?;
    if !meta.is_file() || meta.len() != file.bytes {
        return Err(fail("changed"));
    }
    // A file with other hard links (a pnpm store, say) keeps its data under those names:
    // removing this one frees nothing, and saying otherwise would mislead the next choice.
    let freed = match super::windows_fs::file_link_count(path) {
        Ok(links) if links > 1 => 0,
        _ => meta.len(),
    };
    if permanent {
        std::fs::remove_file(path).map_err(|error| fail(&error.to_string()))?;
    } else {
        recycle(path).map_err(|error| fail(&error))?;
    }
    Ok(freed)
}

pub fn remove(files: &[FileToRemove], permanent: bool) -> RemovalResult {
    match super::protection::current() {
        Ok(protection) => remove_with(files, &protection, permanent),
        Err(_) => refused(files),
    }
}

/// The protection list could not be read: nothing goes, and each item says so.
fn refused(items: &[FileToRemove]) -> RemovalResult {
    RemovalResult {
        removed: 0,
        released_bytes: 0,
        failures: items
            .iter()
            .map(|item| RemovalFailure {
                path: item.path.clone(),
                reason: PROTECTION_UNREADABLE.into(),
            })
            .collect(),
    }
}

pub(crate) fn remove_with(
    files: &[FileToRemove],
    protection: &Protection,
    permanent: bool,
) -> RemovalResult {
    let roots = system_roots();
    let mut result = RemovalResult::default();
    let mut history = Vec::new();
    for file in files {
        match remove_one(file, &roots, protection, permanent) {
            Ok(bytes) => {
                result.removed += 1;
                result.released_bytes += bytes;
                history.push(super::history::HistoryItem {
                    path: file.path.clone(),
                    state: CleanupItemState::Completed,
                    released_bytes: bytes,
                    reason_key: Some(if permanent { "deleted" } else { "recycled" }.into()),
                });
            }
            Err(failure) => {
                history.push(super::history::HistoryItem {
                    path: file.path.clone(),
                    state: CleanupItemState::Skipped,
                    released_bytes: 0,
                    reason_key: Some(failure.reason.clone()),
                });
                result.failures.push(failure);
            }
        }
    }
    // Nothing moved at all is a failed run; anything moved is a finished one, skips and all.
    let state = if result.removed == 0 && !result.failures.is_empty() {
        CleanupTaskState::Failed
    } else {
        CleanupTaskState::Completed
    };
    super::history::append_record(super::history::HistoryRecord {
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        state,
        released_bytes: result.released_bytes,
        items: history,
        title: None,
    });
    result
}

/// Moves the picked files to the Recycle Bin, or deletes them outright when asked: the bin
/// keeps the space until it is emptied.
/// A folder that is never removed whole from here: a drive's root, the user's own folder or
/// one above it, or anything protected.
fn folder_off_limits(path: &Path, roots: &[PathBuf], home: Option<&Path>) -> bool {
    let p = normalized(path);
    // `normalized` drops the trailing backslash, so a drive's root is just `k:`.
    let drive_root = p.ends_with(':');
    let above_home = home.is_some_and(|home| {
        let home = normalized(home);
        home == p || home.starts_with(&format!("{p}\\"))
    });
    drive_root
        || crate::platform::is_volume_root(path)
        || p.matches('\\').count() == 0
        || above_home
        || is_user_folder(&p)
        || is_protected_with(path, roots)
}

/// The user's own folders themselves (Desktop, Documents, Downloads, Pictures, Videos, Music,
/// OneDrive): a marker file lying in one (a requirements.txt on the Desktop) makes it look
/// like a project, and removing that "project" would take the whole folder.
fn is_user_folder(normalized_path: &str) -> bool {
    let known = [
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::picture_dir(),
        dirs::video_dir(),
        dirs::audio_dir(),
    ];
    if known
        .iter()
        .flatten()
        .any(|dir| normalized(dir) == normalized_path)
    {
        return true;
    }
    dirs::home_dir().is_some_and(|home| {
        let home = normalized(&home);
        normalized_path
            .strip_prefix(&format!("{home}\\"))
            .is_some_and(|rest| !rest.contains('\\') && rest.starts_with("onedrive"))
    })
}

fn remove_folder(
    path: &str,
    roots: &[PathBuf],
    home: Option<&Path>,
    protection: &Protection,
    permanent: bool,
) -> Result<(), RemovalFailure> {
    let fail = |reason: &str| RemovalFailure {
        path: path.to_string(),
        reason: reason.to_string(),
    };
    let folder = Path::new(path);
    if folder_off_limits(folder, roots, home)
        || std::fs::canonicalize(folder).is_ok_and(|real| folder_off_limits(&real, roots, home))
    {
        return Err(fail("protected"));
    }
    if protection.is_protected(folder) {
        return Err(fail(USER_PROTECTED));
    }
    let meta = std::fs::symlink_metadata(folder).map_err(|_| fail("missing"))?;
    // A link or other reparse point (a junction, a cloud placeholder) is not the folder the
    // scan measured; removing through it is not what was asked.
    if !meta.is_dir() || super::walker::is_link_or_reparse_point(&meta) {
        return Err(fail("changed"));
    }
    if permanent {
        std::fs::remove_dir_all(folder).map_err(|error| fail(&error.to_string()))
    } else {
        recycle(folder).map_err(|error| fail(&error))
    }
}

/// Removes whole folders (projects), to the Recycle Bin unless `permanent`. `bytes` is what the
/// scan counted for each, which is what the result reports as freed.
pub fn remove_folders(folders: &[FileToRemove], permanent: bool) -> RemovalResult {
    match super::protection::current() {
        Ok(protection) => remove_folders_with(folders, &protection, permanent),
        Err(_) => refused(folders),
    }
}

pub(crate) fn remove_folders_with(
    folders: &[FileToRemove],
    protection: &Protection,
    permanent: bool,
) -> RemovalResult {
    let roots = system_roots();
    let home = dirs::home_dir();
    let mut result = RemovalResult::default();
    let mut history = Vec::new();
    // Outermost first; a folder inside one already removed went with it, and its size was
    // already counted there.
    let mut ordered: Vec<&FileToRemove> = folders.iter().collect();
    ordered.sort_by_key(|folder| normalized(Path::new(&folder.path)).len());
    let mut taken: Vec<String> = Vec::new();
    for folder in ordered {
        let inside = {
            let p = normalized(Path::new(&folder.path));
            taken.iter().any(|t| p.starts_with(&format!("{t}\\")))
        };
        if inside {
            result.removed += 1;
            history.push(super::history::HistoryItem {
                path: folder.path.clone(),
                state: CleanupItemState::Completed,
                released_bytes: 0,
                reason_key: Some(if permanent { "deleted" } else { "recycled" }.into()),
            });
            continue;
        }
        let outcome = remove_folder(&folder.path, &roots, home.as_deref(), protection, permanent);
        if outcome.is_ok() {
            taken.push(normalized(Path::new(&folder.path)));
        }
        history.push(super::history::HistoryItem {
            path: folder.path.clone(),
            state: if outcome.is_ok() {
                CleanupItemState::Completed
            } else {
                CleanupItemState::Skipped
            },
            released_bytes: if outcome.is_ok() { folder.bytes } else { 0 },
            reason_key: Some(match &outcome {
                Ok(()) => if permanent { "deleted" } else { "recycled" }.into(),
                Err(failure) => failure.reason.clone(),
            }),
        });
        match outcome {
            Ok(()) => {
                result.removed += 1;
                result.released_bytes += folder.bytes;
            }
            Err(failure) => result.failures.push(failure),
        }
    }
    super::history::append_record(super::history::HistoryRecord {
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        state: if result.removed == 0 && !result.failures.is_empty() {
            CleanupTaskState::Failed
        } else {
            CleanupTaskState::Completed
        },
        released_bytes: result.released_bytes,
        items: history,
        title: None,
    });
    result
}

#[tauri::command]
pub async fn space_recycle_folders(
    folders: Vec<FileToRemove>,
    permanent: Option<bool>,
) -> Result<RemovalResult, String> {
    let permanent = permanent.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || remove_folders(&folders, permanent))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn space_recycle_files(
    files: Vec<FileToRemove>,
    permanent: Option<bool>,
) -> Result<RemovalResult, String> {
    let permanent = permanent.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || remove(&files, permanent))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // macOS keeps temp folders under /var, which the system-path check refuses first.
    #[cfg(windows)]
    #[test]
    fn a_protected_file_is_not_removed() {
        use crate::space_analysis::protection::{ProtectionList, Rule, RuleKind};
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("keep.bin");
        std::fs::write(&file, vec![1u8; 10]).unwrap();
        let protection = Protection::from_list(&ProtectionList {
            rules: vec![Rule {
                kind: RuleKind::Path,
                value: temp.path().to_string_lossy().into_owned(),
                note: None,
                added_at: 0,
            }],
        });
        let result = remove_with(
            &[FileToRemove {
                path: file.to_string_lossy().into_owned(),
                bytes: 10,
            }],
            &protection,
            true,
        );
        assert_eq!(result.removed, 0);
        assert_eq!(result.failures[0].reason, USER_PROTECTED);
        assert!(file.exists());
    }

    #[test]
    fn climbing_dots_and_verbatim_prefixes_do_not_hide_a_protected_path() {
        let roots = vec![PathBuf::from(r"C:\Windows")];
        for path in [
            r"C:\Users\me\..\..\Windows\test.dll",
            r"\\?\C:\Windows\test.dll",
            r"C:\Windows\.\System32\x.dll",
            r"C:/Users/me/../../Windows/x.dll",
        ] {
            assert!(is_protected_with(Path::new(path), &roots), "{path}");
        }
        assert!(!is_protected_with(
            Path::new(r"C:\Users\me\Windows\x.dll"),
            &roots
        ));
        assert_eq!(
            normalized(Path::new(r"\\?\UNC\srv\share\a")),
            r"\\srv\share\a"
        );
        assert_eq!(normalized(Path::new(r"C:\..\..\x")), r"c:\x");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_in_a_parent_cannot_lead_into_a_protected_folder() {
        let protected = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(protected.path().join("x.dll"), b"x").unwrap();
        let link = outside.path().join("link");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(protected.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        let roots = vec![std::fs::canonicalize(protected.path()).unwrap()];
        let file = FileToRemove {
            path: link.join("x.dll").to_string_lossy().into_owned(),
            bytes: 1,
        };
        assert_eq!(
            remove_one(&file, &roots, &Protection::default(), true)
                .unwrap_err()
                .reason,
            "protected"
        );
        assert!(protected.path().join("x.dll").exists());
        let _ = std::fs::remove_dir(&link);
    }

    #[test]
    fn the_users_own_folders_are_never_removed_whole() {
        let roots: Vec<PathBuf> = Vec::new();
        let home = dirs::home_dir().unwrap();
        if let Some(desktop) = dirs::desktop_dir() {
            assert!(folder_off_limits(&desktop, &roots, Some(&home)));
            assert!(!folder_off_limits(
                &desktop.join("my-app"),
                &roots,
                Some(&home)
            ));
        }
        assert!(folder_off_limits(
            &home.join("OneDrive - Contoso"),
            &roots,
            Some(&home)
        ));
        assert!(!folder_off_limits(
            &home.join("OneDrive").join("app"),
            &roots,
            Some(&home)
        ));
    }

    fn roots() -> Vec<PathBuf> {
        vec![
            PathBuf::from(r"C:\Windows"),
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
            PathBuf::from(r"C:\ProgramData"),
        ]
    }

    #[test]
    fn system_and_program_folders_are_off_limits() {
        for path in [
            r"C:\Windows\Installer\471dfe.msi",
            r"C:\Program Files (x86)\Microsoft\EdgeCore\msedge.dll",
            r"c:\program files\Quark\app.asar",
            r"C:\ProgramData\Package Cache\x.msi",
            r"D:\$Recycle.Bin\S-1\file",
        ] {
            assert!(is_protected_with(Path::new(path), &roots()), "{path}");
        }
        for path in [
            r"C:\Users\me\Downloads\setup.exe",
            r"C:\Windowsy\file",
            r"D:\Program Files Backup\file",
        ] {
            assert!(!is_protected_with(Path::new(path), &roots()), "{path}");
        }
    }

    #[test]
    fn a_whole_project_goes_but_never_a_drive_home_or_system_folder() {
        let home = PathBuf::from(r"C:\Users\me");
        let off = |path: &str| folder_off_limits(Path::new(path), &roots(), Some(&home));
        assert!(off(r"K:\"));
        assert!(off("K:"));
        assert!(off(r"C:\Users"));
        assert!(off(r"C:\Users\me"));
        assert!(off(r"C:\Program Files\App"));
        assert!(!off(r"K:\IdeaProjects\cctar-core"));
        assert!(!off(r"C:\Users\me\code\app"));

        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("app");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src").join("main.rs"), b"fn main() {}").unwrap();
        let path = project.to_string_lossy().into_owned();
        assert!(remove_folder(&path, &[], None, &Protection::default(), true).is_ok());
        assert!(!project.exists());
        assert_eq!(
            remove_folder(&path, &[], None, &Protection::default(), true)
                .unwrap_err()
                .reason,
            "missing"
        );
        let file = dir.path().join("note.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            remove_folder(
                &file.to_string_lossy(),
                &[],
                None,
                &Protection::default(),
                true
            )
            .unwrap_err()
            .reason,
            "changed"
        );
    }

    #[test]
    fn a_file_that_changed_or_went_away_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"12345").unwrap();
        let file = |bytes| FileToRemove {
            path: path.to_string_lossy().into_owned(),
            bytes,
        };
        assert_eq!(
            remove_one(&file(4), &[], &Protection::default(), true)
                .unwrap_err()
                .reason,
            "changed"
        );
        let gone = FileToRemove {
            path: dir.path().join("gone").to_string_lossy().into_owned(),
            bytes: 1,
        };
        assert_eq!(
            remove_one(&gone, &[], &Protection::default(), true)
                .unwrap_err()
                .reason,
            "missing"
        );
        assert!(path.exists());
        // The right size goes.
        assert_eq!(
            remove_one(&file(5), &[], &Protection::default(), true).unwrap(),
            5
        );
        assert!(!path.exists());
    }
}

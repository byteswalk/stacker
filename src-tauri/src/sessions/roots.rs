use super::model::Roots;
use std::path::{Path, PathBuf};

fn env(name: &str) -> Option<String> {
    crate::winenv::get_user_raw(name)
        .or_else(|| std::env::var(name).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn pick(override_value: &str, env_name: Option<&str>, fallback: PathBuf) -> String {
    if !override_value.trim().is_empty() {
        return override_value.trim().to_string();
    }
    env_name
        .and_then(env)
        .unwrap_or_else(|| fallback.to_string_lossy().into_owned())
}

/// The profile folders Claude desktop keeps under `%LOCALAPPDATA%\Claude-Data` since it
/// moved its data out of `%APPDATA%\Claude`. The one the old folder points at comes first
/// (`.user-data-left.<profile>`), then the rest, most recently changed first.
pub fn claude_data_profiles(roaming: &Path, local: &Path) -> Vec<PathBuf> {
    let base = local.join("Claude-Data");
    let mut profiles: Vec<PathBuf> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    let modified = |p: &PathBuf| p.metadata().and_then(|m| m.modified()).ok();
    profiles.sort_by_key(|p| std::cmp::Reverse(modified(p)));
    let named = std::fs::read_dir(roaming.join("Claude"))
        .into_iter()
        .flatten()
        .flatten()
        .find_map(|e| {
            e.file_name()
                .to_str()?
                .strip_prefix(".user-data-left.")
                .map(|p| base.join(p))
        });
    if let Some(pos) = named.and_then(|n| profiles.iter().position(|p| *p == n)) {
        let first = profiles.remove(pos);
        profiles.insert(0, first);
    }
    profiles
}

/// Claude desktop's session index: in its current profile folder if it has one there,
/// else where older versions kept it.
fn claude_desktop_index(roaming: &Path, local: &Path) -> PathBuf {
    claude_data_profiles(roaming, local)
        .into_iter()
        .map(|p| p.join("claude-code-sessions"))
        .find(|p| p.is_dir())
        .unwrap_or_else(|| roaming.join("Claude").join("claude-code-sessions"))
}

/// Custom setting, then the agent's own environment variable, then its default folder.
pub fn resolve(overrides: &Roots) -> Roots {
    let home = dirs::home_dir().unwrap_or_default();
    let roaming = dirs::data_dir().unwrap_or_default();
    let local = dirs::data_local_dir().unwrap_or_default();
    Roots {
        codex: pick(&overrides.codex, Some("CODEX_HOME"), home.join(".codex")),
        claude: pick(
            &overrides.claude,
            Some("CLAUDE_CONFIG_DIR"),
            home.join(".claude"),
        ),
        claude_desktop_index: pick(
            &overrides.claude_desktop_index,
            None,
            claude_desktop_index(&roaming, &local),
        ),
        codebuddy: pick(&overrides.codebuddy, None, home.join(".codebuddy")),
        workbuddy: pick(&overrides.workbuddy, None, home.join(".workbuddy")),
        workbuddy_ai: pick(&overrides.workbuddy_ai, None, home.join(".workbuddy-ai")),
        qoder: pick(&overrides.qoder, None, home.join(".qoder")),
        qoder_cn: pick(&overrides.qoder_cn, None, home.join(".qoder-cn")),
        antigravity: pick(
            &overrides.antigravity,
            None,
            home.join(".gemini").join("antigravity"),
        ),
        trae: pick(
            &overrides.trae,
            None,
            local.join("trae-cli").join("sessions"),
        ),
        mimo: pick(
            &overrides.mimo,
            None,
            home.join(".local").join("share").join("mimocode"),
        ),
        kimi: pick(&overrides.kimi, None, home.join(".kimi-code")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_win() {
        let roots = resolve(&Roots {
            codex: " D:/codex ".into(),
            ..Default::default()
        });
        assert_eq!(roots.codex, "D:/codex");
        assert!(roots.claude_desktop_index.ends_with("claude-code-sessions"));
    }

    #[test]
    fn the_desktop_index_follows_the_moved_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (roaming, local) = (dir.path().join("Roaming"), dir.path().join("Local"));
        let old = roaming.join("Claude").join("claude-code-sessions");
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(claude_desktop_index(&roaming, &local), old);

        for p in ["claude_a", "claude_b"] {
            let index = local
                .join("Claude-Data")
                .join(p)
                .join("claude-code-sessions");
            std::fs::create_dir_all(index).unwrap();
        }
        std::fs::write(roaming.join("Claude").join(".user-data-left.claude_a"), "").unwrap();
        assert_eq!(
            claude_desktop_index(&roaming, &local),
            local
                .join("Claude-Data")
                .join("claude_a")
                .join("claude-code-sessions")
        );
        assert_eq!(claude_data_profiles(&roaming, &local).len(), 2);
    }
}

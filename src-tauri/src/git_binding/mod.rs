//! Binds a Git account to one repository by writing that repository's own `.git/config`,
//! so every terminal and agent working there pushes as that account.

pub(crate) mod check;
pub(crate) mod note;
pub(crate) mod ops;
pub(crate) mod repo;
pub(crate) mod store;
#[cfg(test)]
pub(crate) mod tests;

use ops::BindingView;
use repo::GitCmd;
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| e.to_string())?
}

fn listed(git: &GitCmd) -> Vec<BindingView> {
    ops::list(git, &store::default_path())
}

fn find(id: &str) -> Result<store::GitBinding, String> {
    store::load(&store::default_path())
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| "找不到这条绑定，请刷新后再试。".to_string())
}

#[tauri::command]
pub async fn git_binding_list() -> Result<Vec<BindingView>, String> {
    blocking(|| Ok(listed(&GitCmd::system()?))).await
}

#[tauri::command]
pub async fn git_binding_add(
    path: String,
    platform: String,
    username: String,
) -> Result<Vec<BindingView>, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        let profile = crate::git::resolve_account_profile(&platform, &username)?;
        ops::add(&git, &store::default_path(), Path::new(&path), &profile)?;
        Ok(listed(&git))
    })
    .await
}

#[tauri::command]
pub async fn git_binding_remove(id: String) -> Result<Vec<BindingView>, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        ops::remove(&git, &store::default_path(), &id)?;
        Ok(listed(&git))
    })
    .await
}

#[tauri::command]
pub async fn git_binding_reapply(id: String) -> Result<Vec<BindingView>, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        ops::reapply(&git, &store::default_path(), &id)?;
        Ok(listed(&git))
    })
    .await
}

#[tauri::command]
pub async fn git_binding_set_identity(id: String) -> Result<Vec<BindingView>, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        let binding = find(&id)?;
        let profile = crate::git::saved_profile(&binding.platform, &binding.account)
            .ok_or("找不到这个账号，可能已被移除。")?;
        ops::set_identity(&git, &store::default_path(), &id, &profile)?;
        Ok(listed(&git))
    })
    .await
}

#[tauri::command]
pub async fn git_binding_check(id: String) -> Result<check::CheckReport, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        Ok(check::run(&git, &find(&id)?))
    })
    .await
}

#[derive(Serialize)]
pub struct AgentNote {
    pub text: String,
    /// Shown beside the copy button when gh has no token for the bound GitHub account.
    pub gh_hint: Option<String>,
}

/// True when gh can hand out this account's token. The token it prints is discarded.
fn gh_has_account(account: &str) -> bool {
    let Some(gh) = crate::env::resolve_fresh("gh.exe") else {
        return false;
    };
    let mut command = std::process::Command::new(gh);
    command.args(["auth", "token", "--user", account]);
    crate::git::hide_window(&mut command);
    crate::git::command_output_timeout(command, Duration::from_secs(10))
        .is_ok_and(|out| out.status.success())
}

#[tauri::command]
pub async fn git_binding_agent_note(repo: String) -> Result<AgentNote, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        let views: Vec<BindingView> = listed(&git)
            .into_iter()
            .filter(|v| store::same_repo(&v.binding.repo, &repo))
            .collect();
        let first = views.first().ok_or("这个仓库没有绑定。")?;
        let remotes: Vec<note::NoteRemote> = first
            .remotes
            .iter()
            .map(|remote| note::NoteRemote {
                name: remote.name.clone(),
                place: match (&remote.host, &remote.path) {
                    (Some(host), Some(path)) => format!("{host}/{path}"),
                    _ => remote.url.clone(),
                },
                account: if remote.bound {
                    remote.account.clone()
                } else {
                    None
                },
            })
            .collect();
        let github = views
            .iter()
            .find(|v| v.binding.platform == "github")
            .map(|v| v.binding.account.clone());
        let (gh_account, gh_hint) = match github {
            Some(account) if gh_has_account(&account) => (Some(account), None),
            Some(account) => (
                None,
                Some(format!(
                    "gh 里没有 {account}，说明里省略了 gh 的写法。需要的话先执行 gh auth login 加上这个账号。"
                )),
            ),
            None => (None, None),
        };
        Ok(AgentNote {
            text: note::build(&remotes, gh_account.as_deref()),
            gh_hint,
        })
    })
    .await
}

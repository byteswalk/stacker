use super::repo::{self, GitCmd};
use super::store::{self, GitBinding, Identity};
use crate::git::{profile_host, profile_protocol, GitAccountProfile};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone, Debug)]
pub struct RemoteView {
    pub name: String,
    pub url: String,
    /// None for SSH and local remotes, which credential helpers do not serve.
    pub host: Option<String>,
    pub path: Option<String>,
    /// The account Git will use for this remote, if any is set.
    pub account: Option<String>,
    /// True when a binding of this repository covers the remote's host.
    pub bound: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct BindingView {
    #[serde(flatten)]
    pub binding: GitBinding,
    pub exists: bool,
    pub applied: bool,
    pub remotes: Vec<RemoteView>,
}

fn identity_of(profile: &GitAccountProfile) -> Option<Identity> {
    let name = profile.display_name.as_deref()?.trim();
    let email = profile.email.as_deref()?.trim();
    (!name.is_empty() && !email.is_empty()).then(|| Identity {
        name: name.into(),
        email: email.into(),
    })
}

fn find(list: &[GitBinding], id: &str) -> Result<usize, String> {
    list.iter()
        .position(|b| b.id == id)
        .ok_or_else(|| "找不到这条绑定，请刷新后再试。".to_string())
}

pub fn add(
    git: &GitCmd,
    store_path: &Path,
    dir: &Path,
    profile: &GitAccountProfile,
) -> Result<GitBinding, String> {
    let repo = repo::repo_root(git, dir)?;
    let repo_path = std::path::PathBuf::from(&repo);
    let repo_path = repo_path.as_path();
    let protocol = profile_protocol(profile).to_string();
    let host = profile_host(profile).to_ascii_lowercase();
    let mut all = store::load(store_path);

    let replaced = all
        .iter()
        .position(|b| store::same_repo(&b.repo, &repo) && b.host == host && b.protocol == protocol)
        .map(|index| all.remove(index));
    if let Some(old) = &replaced {
        repo::remove(git, repo_path, old)?;
    }
    // A commit identity the user set in the repository themselves stays theirs.
    let takes_identity = !repo::has_local_identity(git, repo_path)
        && (replaced.as_ref().is_some_and(|old| old.identity.is_some())
            || !all
                .iter()
                .any(|b| store::same_repo(&b.repo, &repo) && b.identity.is_some()));

    let binding = GitBinding {
        id: store::new_id(),
        repo,
        protocol,
        host,
        platform: profile.platform.clone(),
        account: profile.username.clone(),
        identity: if takes_identity {
            identity_of(profile)
        } else {
            None
        },
        created_at: chrono::Local::now().to_rfc3339(),
    };
    repo::write(git, repo_path, &binding)?;
    all.push(binding.clone());
    store::save(store_path, &all)?;
    Ok(binding)
}

pub fn remove(git: &GitCmd, store_path: &Path, id: &str) -> Result<(), String> {
    let mut all = store::load(store_path);
    let binding = all.remove(find(&all, id)?);
    let repo_path = Path::new(&binding.repo);
    // A repository that is gone has nothing left to undo: just drop the record.
    if repo::repo_root(git, repo_path).is_ok() {
        repo::remove(git, repo_path, &binding)?;
    }
    store::save(store_path, &all)
}

pub fn reapply(git: &GitCmd, store_path: &Path, id: &str) -> Result<(), String> {
    let all = store::load(store_path);
    let binding = &all[find(&all, id)?];
    let repo_path = Path::new(&binding.repo);
    repo::repo_root(git, repo_path)?;
    repo::write(git, repo_path, binding)
}

pub fn set_identity(
    git: &GitCmd,
    store_path: &Path,
    id: &str,
    profile: &GitAccountProfile,
) -> Result<(), String> {
    let identity = identity_of(profile).ok_or("这个账号还没设置提交身份，请先在账号上设置。")?;
    let mut all = store::load(store_path);
    let index = find(&all, id)?;
    let repo = all[index].repo.clone();
    let repo_path = Path::new(&repo);
    for other in all.iter_mut().filter(|b| store::same_repo(&b.repo, &repo)) {
        if let Some(old) = other.identity.take() {
            repo::clear_identity(git, repo_path, &old)?;
        }
    }
    repo::write_identity(git, repo_path, &identity)?;
    all[index].identity = Some(identity);
    store::save(store_path, &all)
}

/// Unbinds every repository bound to this account; tries them all before reporting a failure.
pub fn remove_account(
    git: &GitCmd,
    store_path: &Path,
    platform: &str,
    account: &str,
) -> Result<(), String> {
    let ids: Vec<String> = store::load(store_path)
        .into_iter()
        .filter(|b| b.platform == platform && b.account.eq_ignore_ascii_case(account))
        .map(|b| b.id)
        .collect();
    let mut failures = Vec::new();
    for id in ids {
        if let Err(error) = remove(git, store_path, &id) {
            failures.push(error);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("；"))
    }
}

pub fn list(git: &GitCmd, store_path: &Path) -> Vec<BindingView> {
    let all = store::load(store_path);
    all.iter()
        .map(|binding| {
            let repo_path = Path::new(&binding.repo);
            if repo::repo_root(git, repo_path).is_err() {
                return BindingView {
                    binding: binding.clone(),
                    exists: false,
                    applied: false,
                    remotes: Vec::new(),
                };
            }
            let applied = repo::read_state(git, repo_path, &binding.protocol, &binding.host)
                .is_ok_and(|state| repo::is_applied(&state, &binding.account));
            let remotes = repo::remotes(git, repo_path)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, url)| {
                    let parsed = repo::parse_remote(&url);
                    let bound = parsed.as_ref().is_some_and(|remote| {
                        all.iter().any(|b| {
                            store::same_repo(&b.repo, &binding.repo)
                                && b.host == remote.host
                                && b.protocol == remote.protocol
                        })
                    });
                    let account = parsed
                        .as_ref()
                        .and_then(|_| repo::effective_account(git, repo_path, &url));
                    RemoteView {
                        host: parsed.as_ref().map(|remote| remote.host.clone()),
                        path: parsed.map(|remote| remote.path),
                        name,
                        url,
                        account,
                        bound,
                    }
                })
                .collect();
            BindingView {
                binding: binding.clone(),
                exists: true,
                applied,
                remotes,
            }
        })
        .collect()
}

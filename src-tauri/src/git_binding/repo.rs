use super::store::{GitBinding, Identity};
use crate::git::{
    command_error, command_output_timeout, decode_command_bytes, hide_window, output_text,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

/// The credential helper a binding names: Git Credential Manager on Windows, the keychain
/// helper on a Mac — the same stores `credential_args` in git.rs reads and writes.
pub const HELPER: &str = if cfg!(windows) {
    "manager"
} else {
    "osxkeychain"
};

pub fn section(protocol: &str, host: &str) -> String {
    format!("credential.{protocol}://{host}")
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct RemoteUrl {
    pub protocol: String,
    /// A user name written into the URL; Git uses it before any configured one.
    pub user: Option<String>,
    /// Lower-case host, with the port if the URL has one.
    pub host: String,
    /// `owner/repo`, without `.git`.
    pub path: String,
}

/// Only HTTP(S) remotes go through credential helpers; SSH and local paths return None.
pub fn parse_remote(url: &str) -> Option<RemoteUrl> {
    let (protocol, rest) = url.trim().split_once("://")?;
    let protocol = protocol.to_ascii_lowercase();
    if protocol != "https" && protocol != "http" {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    let (user, host) = match authority.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split(':').next().unwrap_or_default();
            ((!user.is_empty()).then(|| user.to_string()), host)
        }
        None => (None, authority),
    };
    if host.is_empty() {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).to_string();
    Some(RemoteUrl {
        protocol,
        user,
        host: host.to_ascii_lowercase(),
        path,
    })
}

/// Git with extra environment: none in the app, a sandboxed global config in tests.
pub struct GitCmd {
    pub exe: PathBuf,
    pub env: Vec<(String, String)>,
}

impl GitCmd {
    pub fn system() -> Result<GitCmd, String> {
        Ok(GitCmd {
            exe: crate::git::ensure_git()?,
            env: Vec::new(),
        })
    }

    pub fn command(&self, repo: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(&self.exe);
        command.arg("-C").arg(repo).args(args);
        for (key, value) in &self.env {
            command.env(key, value);
        }
        hide_window(&mut command);
        command
    }

    pub fn output(&self, repo: &Path, args: &[&str]) -> Result<Output, String> {
        command_output_timeout(self.command(repo, args), Duration::from_secs(10))
    }

    fn run(&self, repo: &Path, args: &[&str], failure: &str) -> Result<(), String> {
        let out = self.output(repo, args)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(command_error(failure, &out))
        }
    }

    /// One value, or None when the key is unset (exit 1) or empty.
    fn get(&self, repo: &Path, args: &[&str]) -> Option<String> {
        let out = self.output(repo, args).ok()?;
        let text = output_text(&out);
        (out.status.success() && !text.is_empty()).then_some(text)
    }
}

/// The main repository folder for `dir`, shared by every worktree, with forward slashes.
pub fn repo_root(git: &GitCmd, dir: &Path) -> Result<String, String> {
    if !dir.is_dir() {
        return Err("这个文件夹不是 Git 仓库。".into());
    }
    let out = git.output(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if !out.status.success() {
        return Err("这个文件夹不是 Git 仓库。".into());
    }
    let common = PathBuf::from(output_text(&out));
    let root = match common.file_name() {
        Some(name) if name.eq_ignore_ascii_case(".git") => {
            common.parent().map(Path::to_path_buf).unwrap_or(common)
        }
        _ => common,
    };
    Ok(root.to_string_lossy().replace('\\', "/"))
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LocalState {
    /// Every helper value in the repository's own config, in order; "" is the reset line.
    pub helpers: Vec<String>,
    pub username: Option<String>,
}

pub fn read_state(
    git: &GitCmd,
    repo: &Path,
    protocol: &str,
    host: &str,
) -> Result<LocalState, String> {
    let section = section(protocol, host);
    let out = git.output(
        repo,
        &[
            "config",
            "--local",
            "--get-all",
            &format!("{section}.helper"),
        ],
    )?;
    // Not trimmed: the first value is the empty reset line.
    let helpers = if out.status.success() {
        decode_command_bytes(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    let username = git.get(
        repo,
        &["config", "--local", "--get", &format!("{section}.username")],
    );
    Ok(LocalState { helpers, username })
}

pub fn is_applied(state: &LocalState, account: &str) -> bool {
    state.helpers.len() == 2
        && state.helpers[0].is_empty()
        && state.helpers[1] == HELPER
        && state
            .username
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(account))
}

fn unset_all(git: &GitCmd, repo: &Path, key: &str) -> Result<(), String> {
    let out = git.output(repo, &["config", "--local", "--unset-all", key])?;
    // 5: the key was not there.
    if out.status.success() || out.status.code() == Some(5) {
        Ok(())
    } else {
        Err(command_error("清除仓库配置失败", &out))
    }
}

pub fn write(git: &GitCmd, repo: &Path, b: &GitBinding) -> Result<(), String> {
    let section = section(&b.protocol, &b.host);
    let helper = format!("{section}.helper");
    unset_all(git, repo, &helper)?;
    git.run(
        repo,
        &["config", "--local", "--add", &helper, ""],
        "写入仓库配置失败",
    )?;
    git.run(
        repo,
        &["config", "--local", "--add", &helper, HELPER],
        "写入仓库配置失败",
    )?;
    git.run(
        repo,
        &[
            "config",
            "--local",
            &format!("{section}.username"),
            &b.account,
        ],
        "写入仓库配置失败",
    )?;
    if let Some(identity) = &b.identity {
        write_identity(git, repo, identity)?;
    }
    Ok(())
}

/// True when the repository's own config already names a commit author.
pub fn has_local_identity(git: &GitCmd, repo: &Path) -> bool {
    ["user.name", "user.email"].iter().any(|key| {
        git.get(repo, &["config", "--local", "--get", key])
            .is_some()
    })
}

pub fn write_identity(git: &GitCmd, repo: &Path, identity: &Identity) -> Result<(), String> {
    git.run(
        repo,
        &["config", "--local", "user.name", &identity.name],
        "写入提交身份失败",
    )?;
    git.run(
        repo,
        &["config", "--local", "user.email", &identity.email],
        "写入提交身份失败",
    )
}

/// Takes out the identity only where it still holds the values Stacker wrote.
pub fn clear_identity(git: &GitCmd, repo: &Path, identity: &Identity) -> Result<(), String> {
    for (key, value) in [
        ("user.name", &identity.name),
        ("user.email", &identity.email),
    ] {
        if git
            .get(repo, &["config", "--local", "--get", key])
            .as_deref()
            == Some(value.as_str())
        {
            unset_all(git, repo, key)?;
        }
    }
    remove_section_if_empty(git, repo, "user");
    Ok(())
}

pub fn remove(git: &GitCmd, repo: &Path, b: &GitBinding) -> Result<(), String> {
    let section = section(&b.protocol, &b.host);
    let state = read_state(git, repo, &b.protocol, &b.host)?;
    if is_applied(&state, &b.account) {
        unset_all(git, repo, &format!("{section}.helper"))?;
        unset_all(git, repo, &format!("{section}.username"))?;
    }
    if let Some(identity) = &b.identity {
        clear_identity(git, repo, identity)?;
    }
    remove_section_if_empty(git, repo, &section);
    Ok(())
}

fn remove_section_if_empty(git: &GitCmd, repo: &Path, section: &str) {
    let pattern = format!("^{}\\.", regex_escape(section));
    let left = git.output(repo, &["config", "--local", "--get-regexp", &pattern]);
    if left.is_ok_and(|out| out.status.code() == Some(1)) {
        let _ = git.output(repo, &["config", "--local", "--remove-section", section]);
    }
}

fn regex_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ".^$*+?()[]{}|\\".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Each remote's name and push URL, sorted by name.
pub fn remotes(git: &GitCmd, repo: &Path) -> Result<Vec<(String, String)>, String> {
    let out = git.output(repo, &["remote"])?;
    if !out.status.success() {
        return Err(command_error("读取远程仓库失败", &out));
    }
    let mut names: Vec<String> = output_text(&out)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    names.sort();
    Ok(names
        .into_iter()
        .filter_map(|name| {
            let url = git.get(repo, &["remote", "get-url", "--push", &name])?;
            Some((name, url))
        })
        .collect())
}

/// The account Git will ask the credential helper for when pushing to `url` from `repo`.
pub fn effective_account(git: &GitCmd, repo: &Path, url: &str) -> Option<String> {
    if let Some(user) = parse_remote(url).and_then(|remote| remote.user) {
        return Some(user);
    }
    git.get(
        repo,
        &["config", "--get-urlmatch", "credential.username", url],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_remotes_split_into_host_and_repository() {
        assert_eq!(
            parse_remote("https://github.com/byteswalk/stacker.git"),
            Some(RemoteUrl {
                protocol: "https".into(),
                user: None,
                host: "github.com".into(),
                path: "byteswalk/stacker".into()
            })
        );
        assert_eq!(
            parse_remote("https://shaxiong@Gitee.com/shaxiong/stacker"),
            Some(RemoteUrl {
                protocol: "https".into(),
                user: Some("shaxiong".into()),
                host: "gitee.com".into(),
                path: "shaxiong/stacker".into()
            })
        );
        assert_eq!(
            parse_remote("http://me:secret@git.local:8080/team/app.git/"),
            Some(RemoteUrl {
                protocol: "http".into(),
                user: Some("me".into()),
                host: "git.local:8080".into(),
                path: "team/app".into()
            })
        );
    }

    #[test]
    fn ssh_and_local_remotes_are_not_bindable() {
        assert_eq!(parse_remote("git@github.com:byteswalk/stacker.git"), None);
        assert_eq!(
            parse_remote("ssh://git@github.com/byteswalk/stacker.git"),
            None
        );
        assert_eq!(parse_remote("D:/backup/stacker.git"), None);
    }

    #[test]
    fn the_credential_section_names_protocol_and_host() {
        assert_eq!(
            section("https", "github.com"),
            "credential.https://github.com"
        );
    }
}

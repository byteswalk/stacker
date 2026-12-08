use super::repo::{self, GitCmd};
use super::store::GitBinding;
use crate::git::{
    command_output_with_input, profile_base_url, saved_profile, verify_custom_service_token,
    verify_platform_token,
};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

#[derive(Serialize, Clone, Debug)]
pub struct RemotePush {
    pub name: String,
    pub url: String,
    pub push: Option<bool>,
}

#[derive(Serialize, Clone, Debug)]
pub struct CheckReport {
    /// ok, no_push, changed, missing_repo, no_token, wrong_account or failed.
    pub status: &'static str,
    pub message: String,
    pub login: Option<String>,
    pub remotes: Vec<RemotePush>,
}

fn report(status: &'static str, message: impl Into<String>) -> CheckReport {
    CheckReport {
        status,
        message: message.into(),
        login: None,
        remotes: Vec::new(),
    }
}

pub fn credential_input(protocol: &str, host: &str) -> String {
    format!("protocol={protocol}\nhost={host}\n\n")
}

pub fn token_from_fill(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .find_map(|line| line.trim_end_matches('\r').strip_prefix("password="))
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

pub fn parse_push_permission(platform: &str, body: &str) -> Option<bool> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    match platform {
        "github" => value["permissions"]["push"].as_bool(),
        "gitee" => value["permission"]["push"].as_bool(),
        _ => None,
    }
}

/// Asks Git for the token exactly as a push from this repository would, with no prompt.
/// The token stays in this process: it is never returned to the page or logged.
fn fill_token(git: &GitCmd, b: &GitBinding) -> Result<Option<String>, String> {
    let mut command = git.command(Path::new(&b.repo), &["credential", "fill"]);
    command
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = command_output_with_input(
        command,
        &credential_input(&b.protocol, &b.host),
        Duration::from_secs(20),
    )?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(token_from_fill(&String::from_utf8_lossy(&out.stdout)))
}

/// The login the token belongs to; None when the service has no way to say.
fn token_login(b: &GitBinding, token: &str) -> Result<Option<String>, String> {
    match b.platform.as_str() {
        "github" | "gitee" => {
            verify_platform_token(&b.platform, token).map(|user| Some(user.login))
        }
        _ => {
            let Some(profile) = saved_profile(&b.platform, &b.account) else {
                return Ok(None);
            };
            verify_custom_service_token(&profile_base_url(&profile), &b.account, token)
                .map(|found| found.map(|verified| verified.user.login))
        }
    }
}

fn push_permission(platform: &str, token: &str, path: &str) -> Option<bool> {
    let (url, authorization) = match platform {
        "github" => (
            format!("https://api.github.com/repos/{path}"),
            format!("Bearer {token}"),
        ),
        "gitee" => (
            format!("https://gitee.com/api/v5/repos/{path}"),
            format!("token {token}"),
        ),
        _ => return None,
    };
    let agent = crate::agents::net::http()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(15))
        .build();
    let response = agent
        .get(&url)
        .set("Authorization", &authorization)
        .set("Accept", "application/json")
        .set("User-Agent", "Stacker")
        .call();
    let body = match response {
        Ok(response) => response.into_string().ok()?,
        // The token was just verified, so a 404 means this account cannot see the
        // repository: it is missing or private to others, and a push would fail.
        Err(ureq::Error::Status(404, _)) => return Some(false),
        Err(_) => return None,
    };
    parse_push_permission(platform, &body)
}

pub fn run(git: &GitCmd, b: &GitBinding) -> CheckReport {
    let repo_path = Path::new(&b.repo);
    if repo::repo_root(git, repo_path).is_err() {
        return report("missing_repo", "仓库已删除或移动，可以移除这条记录。");
    }
    let state = match repo::read_state(git, repo_path, &b.protocol, &b.host) {
        Ok(state) => state,
        Err(error) => return report("failed", error),
    };
    if !repo::is_applied(&state, &b.account) {
        let helpers = if state.helpers.is_empty() {
            "未设置".to_string()
        } else {
            state
                .helpers
                .iter()
                .map(|h| {
                    if h.is_empty() {
                        "（清空）"
                    } else {
                        h.as_str()
                    }
                })
                .collect::<Vec<_>>()
                .join("、")
        };
        return report(
            "changed",
            format!(
                "仓库里的设置已被改动：用户名 {}，凭据助手 {helpers}。可以重新应用。",
                state.username.as_deref().unwrap_or("未设置")
            ),
        );
    }
    let token = match fill_token(git, b) {
        Ok(Some(token)) => token,
        Ok(None) => {
            return report(
                "no_token",
                format!(
                    "本机凭据里没有 {} 的令牌，请在 Stacker 里重新添加这个账号的令牌。",
                    b.account
                ),
            )
        }
        Err(error) => return report("failed", error),
    };
    let login = match token_login(b, &token) {
        Ok(login) => login,
        Err(error) => return report("failed", error),
    };
    if let Some(login) = &login {
        if !login.eq_ignore_ascii_case(&b.account) {
            return CheckReport {
                login: Some(login.clone()),
                ..report(
                    "wrong_account",
                    format!(
                        "取到的令牌属于 {login}，不是 {}。请重新添加 {} 的令牌。",
                        b.account, b.account
                    ),
                )
            };
        }
    }
    let remotes: Vec<RemotePush> = repo::remotes(git, repo_path)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, url)| {
            let remote = repo::parse_remote(&url)?;
            (remote.host == b.host && remote.protocol == b.protocol).then(|| RemotePush {
                push: push_permission(&b.platform, &token, &remote.path),
                name,
                url,
            })
        })
        .collect();
    let denied: Vec<&str> = remotes
        .iter()
        .filter(|r| r.push == Some(false))
        .map(|r| r.name.as_str())
        .collect();
    let (status, message) = if !denied.is_empty() {
        (
            "no_push",
            format!("{} 对 {} 没有推送权限。", b.account, denied.join("、")),
        )
    } else if !remotes.is_empty() && remotes.iter().all(|r| r.push == Some(true)) {
        ("ok", format!("{} 已认证，可推送。", b.account))
    } else {
        ("ok", format!("{} 已认证，推送权限未知。", b.account))
    };
    CheckReport {
        status,
        message,
        login,
        remotes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_binding::tests::{github, Sandbox};

    #[test]
    fn the_credential_request_names_only_protocol_and_host() {
        assert_eq!(
            credential_input("https", "github.com"),
            "protocol=https\nhost=github.com\n\n"
        );
    }

    #[test]
    fn the_token_is_read_from_fill_output() {
        assert_eq!(
            token_from_fill("protocol=https\nhost=github.com\nusername=a\npassword=ghp_x\n")
                .as_deref(),
            Some("ghp_x")
        );
        assert_eq!(
            token_from_fill("protocol=https\r\npassword=t\r\n").as_deref(),
            Some("t")
        );
        assert_eq!(token_from_fill("protocol=https\npassword=\n"), None);
        assert_eq!(token_from_fill(""), None);
    }

    #[test]
    fn push_permission_is_read_per_platform() {
        assert_eq!(
            parse_push_permission("github", r#"{"permissions":{"admin":false,"push":true}}"#),
            Some(true)
        );
        assert_eq!(
            parse_push_permission("gitee", r#"{"permission":{"pull":true,"push":false}}"#),
            Some(false)
        );
        assert_eq!(parse_push_permission("github", r#"{"name":"x"}"#), None);
        assert_eq!(
            parse_push_permission("custom:git.local", r#"{"permissions":{"push":true}}"#),
            None
        );
        assert_eq!(parse_push_permission("github", "not json"), None);
    }

    #[test]
    fn a_missing_repository_is_reported_before_anything_runs() {
        let sandbox = Sandbox::new();
        let gone = sandbox.repo("gone");
        let binding = github(&gone, "byteswalk", false);
        std::fs::remove_dir_all(&gone).unwrap();
        assert_eq!(run(&sandbox.git(), &binding).status, "missing_repo");
    }

    #[test]
    fn an_edited_binding_is_reported_as_changed() {
        let sandbox = Sandbox::new();
        let git = sandbox.git();
        let repo_dir = sandbox.repo("r");
        let binding = github(&repo_dir, "byteswalk", false);
        repo::write(&git, &repo_dir, &binding).unwrap();
        sandbox.local(
            &repo_dir,
            &[
                "config",
                "credential.https://github.com.username",
                "someone",
            ],
        );
        let report = run(&git, &binding);
        assert_eq!(report.status, "changed");
        assert!(report.message.contains("someone"), "{}", report.message);
    }
}

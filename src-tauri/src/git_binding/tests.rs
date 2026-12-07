use super::repo::{self, GitCmd};
use super::store::{GitBinding, Identity};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A temporary home for Git: its own global config holding the gh helper the way this
/// machine has it, no system config, and repositories under a temp folder.
pub(crate) struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    pub(crate) fn new() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("global.gitconfig"),
            "[credential \"https://github.com\"]\n\thelper =\n\thelper = !gh auth git-credential\n",
        )
        .unwrap();
        Sandbox { dir }
    }

    pub(crate) fn git(&self) -> GitCmd {
        GitCmd {
            exe: PathBuf::from("git"),
            env: vec![
                (
                    "GIT_CONFIG_GLOBAL".into(),
                    self.dir
                        .path()
                        .join("global.gitconfig")
                        .to_string_lossy()
                        .into(),
                ),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ],
        }
    }

    pub(crate) fn store(&self) -> PathBuf {
        self.dir.path().join("git-bindings.json")
    }

    /// A new repository with an `origin` on GitHub and a `gitee` remote that names its user.
    pub(crate) fn repo(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        self.local(&path, &["init", "-q"]);
        self.local(
            &path,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/byteswalk/stacker.git",
            ],
        );
        self.local(
            &path,
            &[
                "remote",
                "add",
                "gitee",
                "https://shaxiong@gitee.com/shaxiong/stacker.git",
            ],
        );
        path
    }

    /// Runs git in `repo` with the sandbox's config and returns stdout, untrimmed.
    pub(crate) fn local(&self, repo: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo).args(args);
        for (key, value) in self.git().env {
            command.env(key, value);
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    }
}

pub(crate) fn github(repo: &Path, account: &str, identity: bool) -> GitBinding {
    GitBinding {
        id: format!("id-{account}"),
        repo: repo.to_string_lossy().replace('\\', "/"),
        protocol: "https".into(),
        host: "github.com".into(),
        platform: "github".into(),
        account: account.into(),
        identity: identity.then(|| Identity {
            name: account.into(),
            email: format!("{account}@users.noreply.github.com"),
        }),
        created_at: "2026-12-07T10:00:00+08:00".into(),
    }
}

#[test]
fn the_root_is_found_from_a_subfolder_and_a_plain_folder_is_refused() {
    let sandbox = Sandbox::new();
    // A folder name with Chinese and a space, spelled with escapes.
    let repo = sandbox.repo("\u{4e2d}\u{6587} \u{9879}\u{76ee}");
    let sub = repo.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let root = repo::repo_root(&sandbox.git(), &sub).unwrap();
    assert!(
        root.ends_with("/\u{4e2d}\u{6587} \u{9879}\u{76ee}"),
        "{root}"
    );
    assert!(!root.contains('\\'));
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(
        repo::repo_root(&sandbox.git(), plain.path()).unwrap_err(),
        "这个文件夹不是 Git 仓库。"
    );
}

#[test]
fn a_binding_replaces_the_global_helper_in_its_repository_only() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let bound = sandbox.repo("bound");
    let other = sandbox.repo("other");
    repo::write(&git, &bound, &github(&bound, "byteswalk", true)).unwrap();

    let helpers = sandbox.local(
        &bound,
        &[
            "config",
            "--local",
            "--get-all",
            "credential.https://github.com.helper",
        ],
    );
    assert_eq!(helpers, format!("\n{}\n", repo::HELPER));
    assert_eq!(
        repo::effective_account(&git, &bound, "https://github.com/byteswalk/stacker.git")
            .as_deref(),
        Some("byteswalk")
    );
    assert_eq!(
        sandbox.local(&bound, &["config", "user.name"]).trim(),
        "byteswalk"
    );

    let untouched = sandbox.local(
        &other,
        &[
            "config",
            "--get-all",
            "credential.https://github.com.helper",
        ],
    );
    assert_eq!(untouched, "\n!gh auth git-credential\n");
    assert_eq!(
        repo::effective_account(&git, &other, "https://github.com/byteswalk/stacker.git"),
        None
    );
}

#[test]
fn a_user_in_the_remote_url_wins_over_config() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    assert_eq!(
        repo::effective_account(
            &sandbox.git(),
            &repo,
            "https://shaxiong@gitee.com/shaxiong/stacker.git"
        )
        .as_deref(),
        Some("shaxiong")
    );
}

#[test]
fn state_reads_back_what_was_written_and_notices_edits() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = github(&repo, "byteswalk", false);
    repo::write(&git, &repo, &binding).unwrap();
    let state = repo::read_state(&git, &repo, "https", "github.com").unwrap();
    assert!(repo::is_applied(&state, "byteswalk"));

    sandbox.local(
        &repo,
        &[
            "config",
            "credential.https://github.com.username",
            "someone",
        ],
    );
    let state = repo::read_state(&git, &repo, "https", "github.com").unwrap();
    assert!(!repo::is_applied(&state, "byteswalk"));
    assert_eq!(state.username.as_deref(), Some("someone"));
}

#[test]
fn removing_takes_out_only_what_stacker_wrote() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    sandbox.local(&repo, &["config", "core.autocrlf", "input"]);
    sandbox.local(
        &repo,
        &[
            "config",
            "credential.https://github.com.useHttpPath",
            "true",
        ],
    );
    let binding = github(&repo, "byteswalk", true);
    repo::write(&git, &repo, &binding).unwrap();
    repo::remove(&git, &repo, &binding).unwrap();

    let config = std::fs::read_to_string(repo.join(".git").join("config")).unwrap();
    assert!(config.contains("autocrlf = input"), "{config}");
    assert!(
        config.contains("useHttpPath = true"),
        "the user's own key in the same section stays: {config}"
    );
    assert!(
        !config.contains("manager") && !config.contains("osxkeychain"),
        "{config}"
    );
    assert!(!config.contains("= byteswalk"), "{config}");
    assert!(!config.contains("[user]"), "{config}");
}

#[test]
fn removing_leaves_no_empty_section_behind() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = github(&repo, "byteswalk", false);
    repo::write(&git, &repo, &binding).unwrap();
    repo::remove(&git, &repo, &binding).unwrap();
    let config = std::fs::read_to_string(repo.join(".git").join("config")).unwrap();
    assert!(!config.contains("credential"), "{config}");
}

#[test]
fn removing_keeps_keys_the_user_changed() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = github(&repo, "byteswalk", true);
    repo::write(&git, &repo, &binding).unwrap();
    sandbox.local(
        &repo,
        &[
            "config",
            "credential.https://github.com.username",
            "someone",
        ],
    );
    sandbox.local(&repo, &["config", "user.name", "Someone Else"]);
    repo::remove(&git, &repo, &binding).unwrap();
    assert_eq!(
        sandbox
            .local(&repo, &["config", "credential.https://github.com.username"])
            .trim(),
        "someone"
    );
    assert_eq!(
        sandbox.local(&repo, &["config", "user.name"]).trim(),
        "Someone Else"
    );
}

#[test]
fn remotes_list_push_urls() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    sandbox.local(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://github.com/byteswalk/push-only.git",
        ],
    );
    let remotes = repo::remotes(&sandbox.git(), &repo).unwrap();
    assert_eq!(
        remotes,
        vec![
            (
                "gitee".to_string(),
                "https://shaxiong@gitee.com/shaxiong/stacker.git".to_string()
            ),
            (
                "origin".to_string(),
                "https://github.com/byteswalk/push-only.git".to_string()
            ),
        ]
    );
}

use super::ops;
use crate::git::GitAccountProfile;

fn profile(platform: &str, username: &str, with_identity: bool) -> GitAccountProfile {
    GitAccountProfile {
        platform: platform.into(),
        username: username.into(),
        display_name: with_identity.then(|| username.to_string()),
        email: with_identity.then(|| format!("{username}@example.com")),
        authenticated: true,
        token_verified: true,
        ..Default::default()
    }
}

#[test]
fn binding_two_hosts_keeps_both_and_one_identity() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let github = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    let gitee = ops::add(
        &git,
        &sandbox.store(),
        &repo.join(".git"),
        &profile("gitee", "shaxiong", true),
    )
    .unwrap();
    assert!(github.identity.is_some());
    assert!(
        gitee.identity.is_none(),
        "the first binding keeps the identity"
    );
    assert_eq!(gitee.repo, github.repo);

    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 2);
    assert!(views.iter().all(|view| view.exists && view.applied));
    let origin = views[0]
        .remotes
        .iter()
        .find(|r| r.name == "origin")
        .unwrap();
    assert_eq!(
        (origin.account.as_deref(), origin.bound),
        (Some("byteswalk"), true)
    );
    assert_eq!(
        sandbox.local(&repo, &["config", "user.name"]).trim(),
        "byteswalk"
    );
}

#[test]
fn binding_the_same_host_again_replaces_the_account() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    let second = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "nexatunnel", true),
    )
    .unwrap();
    assert!(
        second.identity.is_some(),
        "the replacement takes over the identity"
    );
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].binding.account, "nexatunnel");
    assert_eq!(
        sandbox.local(&repo, &["config", "user.name"]).trim(),
        "nexatunnel"
    );
    assert_eq!(
        sandbox.local(
            &repo,
            &[
                "config",
                "--local",
                "--get-all",
                "credential.https://github.com.helper"
            ]
        ),
        format!("\n{}\n", repo::HELPER)
    );
}

#[test]
fn the_identity_can_move_to_another_binding() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    let gitee = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("gitee", "shaxiong", true),
    )
    .unwrap();
    ops::set_identity(
        &git,
        &sandbox.store(),
        &gitee.id,
        &profile("gitee", "shaxiong", true),
    )
    .unwrap();
    assert_eq!(
        sandbox.local(&repo, &["config", "user.name"]).trim(),
        "shaxiong"
    );
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(
        views
            .iter()
            .filter(|v| v.binding.identity.is_some())
            .count(),
        1
    );
}

#[test]
fn an_account_without_identity_binds_credentials_only() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", false),
    )
    .unwrap();
    assert!(binding.identity.is_none());
    assert_eq!(
        sandbox.local(&repo, &["config", "--local", "user.name"]),
        ""
    );
    let err = ops::set_identity(
        &git,
        &sandbox.store(),
        &binding.id,
        &profile("github", "byteswalk", false),
    )
    .unwrap_err();
    assert_eq!(err, "这个账号还没设置提交身份，请先在账号上设置。");
}

#[test]
fn reapply_restores_an_edited_binding() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", false),
    )
    .unwrap();
    sandbox.local(
        &repo,
        &[
            "config",
            "credential.https://github.com.username",
            "someone",
        ],
    );
    assert!(!ops::list(&git, &sandbox.store())[0].applied);
    ops::reapply(&git, &sandbox.store(), &binding.id).unwrap();
    assert!(ops::list(&git, &sandbox.store())[0].applied);
}

#[test]
fn a_deleted_repository_shows_as_missing_and_can_be_forgotten() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("gone");
    let binding = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    std::fs::remove_dir_all(&repo).unwrap();
    let views = ops::list(&git, &sandbox.store());
    assert!(!views[0].exists);
    assert!(views[0].remotes.is_empty());
    ops::remove(&git, &sandbox.store(), &binding.id).unwrap();
    assert!(ops::list(&git, &sandbox.store()).is_empty());
}

#[test]
fn removing_an_account_unbinds_all_its_repositories() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let a = sandbox.repo("a");
    let b = sandbox.repo("b");
    ops::add(
        &git,
        &sandbox.store(),
        &a,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    ops::add(
        &git,
        &sandbox.store(),
        &b,
        &profile("github", "byteswalk", true),
    )
    .unwrap();
    ops::add(
        &git,
        &sandbox.store(),
        &b,
        &profile("gitee", "shaxiong", false),
    )
    .unwrap();
    ops::remove_account(&git, &sandbox.store(), "github", "ByteSwalk").unwrap();
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].binding.account, "shaxiong");
    assert_eq!(
        sandbox.local(
            &a,
            &[
                "config",
                "--local",
                "--get-all",
                "credential.https://github.com.helper"
            ]
        ),
        ""
    );
}

#[test]
fn a_plain_folder_is_refused_without_writing_anything() {
    let sandbox = Sandbox::new();
    let plain = tempfile::tempdir().unwrap();
    let err = ops::add(
        &sandbox.git(),
        &sandbox.store(),
        plain.path(),
        &profile("github", "byteswalk", true),
    )
    .unwrap_err();
    assert_eq!(err, "这个文件夹不是 Git 仓库。");
    assert!(!sandbox.store().exists());
}

#[test]
fn an_identity_the_user_set_in_the_repository_is_kept() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    sandbox.local(
        &repo,
        &["config", "user.email", "me@users.noreply.github.com"],
    );
    let binding = ops::add(
        &git,
        &sandbox.store(),
        &repo,
        &profile("gitee", "shaxiong", true),
    )
    .unwrap();
    assert!(binding.identity.is_none());
    assert_eq!(
        sandbox
            .local(&repo, &["config", "--local", "user.email"])
            .trim(),
        "me@users.noreply.github.com"
    );
    assert_eq!(
        sandbox.local(&repo, &["config", "--local", "user.name"]),
        ""
    );
    ops::remove(&git, &sandbox.store(), &binding.id).unwrap();
    assert_eq!(
        sandbox
            .local(&repo, &["config", "--local", "user.email"])
            .trim(),
        "me@users.noreply.github.com"
    );
}

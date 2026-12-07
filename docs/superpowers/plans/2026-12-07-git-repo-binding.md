# Git 账号绑定到仓库 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 Git 页把账号绑定到具体仓库：写进仓库 `.git/config`，让任何终端、任何智能体在这个仓库里 `git push` 都用绑定的账号，不再需要 `gh auth switch`。

**Architecture:** 新增 Rust 模块 `src-tauri/src/git_binding/`（记录、仓库配置读写、检查、智能体说明、Tauri 命令），复用 `git.rs` 里的账号、凭据和进程工具（改成 `pub(crate)`）。前端新增 `src/features/git/`（接口封装 + 「仓库绑定」区块），`Git.tsx` 只加入口。

**Tech Stack:** Rust（Tauri 2 命令、serde、ureq、chrono、tempfile 测试），React + TypeScript，vitest + jsdom。

**Spec:** `docs/superpowers/specs/2026-12-06-git-account-binding-design.md`

## Global Constraints

- 只写仓库的 `.git/config`（`git config --local`）。**任何代码和测试都不得改用户的全局 `.gitconfig`**。
- 写入的键：`credential.<protocol>://<host>.helper` 两条（先空值、再 `manager`；Mac 上是 `osxkeychain`）、`credential.<protocol>://<host>.username`，以及可选的 `user.name`、`user.email`。
- 令牌只在后端使用：不返回前端、不写日志、不落盘。`git credential fill` 时设 `GCM_INTERACTIVE=never`、`GIT_TERMINAL_PROMPT=0`。
- 记录文件：`dirs::data_dir()/stacker/git-bindings.json`。
- 同一仓库同一主机只能绑一个账号，再绑就替换。一个仓库只有一个提交身份，默认归第一个带身份的绑定。
- 解绑只删 Stacker 写的键，并且只在值和记录一致时才删。
- 集成测试用 `GIT_CONFIG_GLOBAL` 指向临时文件，并设 `GIT_CONFIG_NOSYSTEM=1`。
- 界面文字用简体中文；内容距边缘 15px，沿用 Git 页现有的 `grouphd` / `gitacc` / `srcrow` 样式。
- 检查命令：Rust 用 `cargo test --manifest-path src-tauri/Cargo.toml git_binding`，前端用 `npm test -- src/features/git` 和 `npm run typecheck`（不要用 `tsc --noEmit -p .`）。

---

## File Structure

| 文件 | 职责 |
|---|---|
| `src-tauri/src/git.rs`（改） | 放开若干函数为 `pub(crate)`；抽出 `command_output_with_input`；删账号时一并解绑 |
| `src-tauri/src/git_binding/mod.rs` | Tauri 命令；把命令接到下面几个文件 |
| `src-tauri/src/git_binding/store.rs` | `GitBinding` 记录的读写 |
| `src-tauri/src/git_binding/repo.rs` | 运行 git、解析远程地址、读写仓库配置 |
| `src-tauri/src/git_binding/ops.rs` | 绑定、解绑、重新应用、设提交身份、列出（可在测试里注入 git 与记录路径） |
| `src-tauri/src/git_binding/check.rs` | 取令牌、核对账号、查推送权限 |
| `src-tauri/src/git_binding/note.rs` | 给智能体的说明文字 |
| `src-tauri/src/git_binding/tests.rs` | 用临时仓库的集成测试 |
| `src-tauri/src/lib.rs`（改） | `mod git_binding;`，注册命令 |
| `src/features/git/api.ts` | 类型、invoke 封装、纯函数（分组、状态色） |
| `src/features/git/api.test.ts` | 纯函数测试 |
| `src/features/git/Bindings.tsx` | 「仓库绑定」区块 |
| `src/features/git/Bindings.test.tsx` | 区块测试 |
| `src/pages/Git.tsx`（改） | 「绑定到仓库」按钮、「设为全局」说明、删除账号时提示绑定 |

**Ruling（对 spec 的细化）：** spec 写的是单文件 `git_binding.rs`。这里拆成目录模块，因为测试和检查逻辑放进一个文件会超过 600 行，违背「不再做大文件」的初衷。spec 记录字段里的 `identity` 落成 `Option<Identity{name,email}>`，因为解绑时要按原值比对。另外加了 `protocol` 字段，供自建 http 服务使用。

---

### Task 1: 放开 git.rs 的工具函数

**Files:**
- Modify: `src-tauri/src/git.rs`

**Interfaces:**
- Produces（后续任务按这些名字调用）：
  - `pub(crate) fn ensure_git() -> Result<PathBuf, String>`
  - `pub(crate) fn hide_window(cmd: &mut Command)`
  - `pub(crate) fn command_output_timeout(command: Command, timeout: Duration) -> Result<Output, String>`
  - `pub(crate) fn command_output_with_input(cmd: Command, input: &str, timeout: Duration) -> Result<Output, String>`（新）
  - `pub(crate) fn output_text(out: &Output) -> String`、`pub(crate) fn decode_command_bytes(bytes: &[u8]) -> String`、`pub(crate) fn command_error(prefix: &str, out: &Output) -> String`
  - `pub(crate) fn resolve_account_profile(platform: &str, username: &str) -> Result<GitAccountProfile, String>`
  - `pub(crate) fn profile_host(profile: &GitAccountProfile) -> String`、`pub(crate) fn profile_protocol(profile: &GitAccountProfile) -> &'static str`、`pub(crate) fn profile_base_url(profile: &GitAccountProfile) -> String`
  - `pub(crate) fn verify_platform_token(platform: &str, token: &str) -> Result<PlatformUser, String>`，其中 `pub(crate) struct PlatformUser { pub(crate) login: String, ... }`
  - `pub(crate) fn verify_custom_service_token(base_url: &str, requested_username: &str, token: &str) -> Result<Option<CustomServiceVerification>, String>`，其中 `pub(crate) struct CustomServiceVerification { ..., pub(crate) user: PlatformUser }`
  - `pub(crate) fn saved_profile(platform: &str, username: &str) -> Option<GitAccountProfile>`（新）

- [ ] **Step 1: 抽出 `command_output_with_input`**

把 `run_output_with_input`（约 :3042）的主体移进新函数，原函数改成调用它：

```rust
fn run_output_with_input(
    program: &Path,
    args: &[&str],
    input: &str,
    timeout: Duration,
) -> Result<Output, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    hide_window(&mut cmd);
    command_output_with_input(cmd, input, timeout)
}

/// Runs a prepared command, writing `input` to its stdin. The caller sets the program,
/// arguments, working folder and environment; pipes are set here.
pub(crate) fn command_output_with_input(
    mut cmd: Command,
    input: &str,
    timeout: Duration,
) -> Result<Output, String> {
    cmd.stdin(Stdio::piped());
    hide_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let stdout_handle = drain_pipe(child.stdout.take());
    let stderr_handle = drain_pipe(child.stderr.take());
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(error) = stdin.write_all(input.as_bytes()) {
            terminate_process_tree(pid);
            let _ = child.kill();
            let _ = child.wait();
            // A grandchild may still hold the pipes: detach the readers, never join here.
            drop((stdout_handle, stderr_handle));
            return Err(error.to_string());
        }
    }
    wait_child_output_timeout(
        child,
        stdout_handle,
        stderr_handle,
        timeout,
        "凭据管理器响应超时。",
    )
}
```

- [ ] **Step 2: 加 `saved_profile`，并改可见性**

在 `resolve_account_profile` 后面加：

```rust
/// The account's saved details, whether or not its token is still in the credential store.
pub(crate) fn saved_profile(platform: &str, username: &str) -> Option<GitAccountProfile> {
    let platform = normalize_platform(platform).ok()?;
    load_account_profiles().into_iter().find(|profile| {
        profile.platform == platform && profile.username.eq_ignore_ascii_case(username)
    })
}
```

把 Interfaces 里列出的其余函数和两个结构体（含 `login`、`user` 字段）的 `fn`/`struct` 前面加上 `pub(crate)`。函数体不改。

- [ ] **Step 3: 编译并跑现有测试**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git::`
Expected: 现有 git 测试全部 PASS，没有新的警告（`dead_code` 警告在 Task 3 用上之后会消失，此时允许出现）。

- [ ] **Step 4: Commit**

```bash
git add src-tauri/src/git.rs
git commit -m "refactor(git): share credential and process helpers with repository binding"
```

---

### Task 2: 记录和远程地址解析（纯逻辑）

**Files:**
- Create: `src-tauri/src/git_binding/mod.rs`、`src-tauri/src/git_binding/store.rs`、`src-tauri/src/git_binding/repo.rs`
- Modify: `src-tauri/src/lib.rs`（加 `mod git_binding;`，放在 `mod git;` 下一行）

**Interfaces:**
- Produces:
  - `store::Identity { name: String, email: String }`
  - `store::GitBinding { id, repo, protocol, host, platform, account: String, identity: Option<Identity>, created_at: String }`
  - `store::default_path() -> PathBuf`、`store::load(path: &Path) -> Vec<GitBinding>`、`store::save(path: &Path, list: &[GitBinding]) -> Result<(), String>`、`store::same_repo(a: &str, b: &str) -> bool`、`store::new_id() -> String`
  - `repo::HELPER: &str`、`repo::section(protocol: &str, host: &str) -> String`
  - `repo::RemoteUrl { protocol, user: Option<String>, host, path }`、`repo::parse_remote(url: &str) -> Option<RemoteUrl>`

- [ ] **Step 1: 写 `mod.rs` 骨架**

```rust
//! Binds a Git account to one repository by writing that repository's own `.git/config`,
//! so every terminal and agent working there pushes as that account.

pub(crate) mod repo;
pub(crate) mod store;
```

- [ ] **Step 2: 写失败的测试，放在 `store.rs` 和 `repo.rs` 的末尾**

`store.rs` 末尾：

```rust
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
            identity: Some(Identity { name: "byteswalk".into(), email: "b@users.noreply.github.com".into() }),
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
```

`repo.rs` 末尾：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_remotes_split_into_host_and_repository() {
        assert_eq!(
            parse_remote("https://github.com/byteswalk/stacker.git"),
            Some(RemoteUrl { protocol: "https".into(), user: None, host: "github.com".into(), path: "byteswalk/stacker".into() })
        );
        assert_eq!(
            parse_remote("https://shaxiong@Gitee.com/shaxiong/stacker"),
            Some(RemoteUrl { protocol: "https".into(), user: Some("shaxiong".into()), host: "gitee.com".into(), path: "shaxiong/stacker".into() })
        );
        assert_eq!(
            parse_remote("http://me:secret@git.local:8080/team/app.git/"),
            Some(RemoteUrl { protocol: "http".into(), user: Some("me".into()), host: "git.local:8080".into(), path: "team/app".into() })
        );
    }

    #[test]
    fn ssh_and_local_remotes_are_not_bindable() {
        assert_eq!(parse_remote("git@github.com:byteswalk/stacker.git"), None);
        assert_eq!(parse_remote("ssh://git@github.com/byteswalk/stacker.git"), None);
        assert_eq!(parse_remote("D:/backup/stacker.git"), None);
    }

    #[test]
    fn the_credential_section_names_protocol_and_host() {
        assert_eq!(section("https", "github.com"), "credential.https://github.com");
    }
}
```

- [ ] **Step 3: 运行，确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 编译失败，提示 `load`、`parse_remote` 等未定义。

- [ ] **Step 4: 实现 `store.rs`（放在测试模块上方）**

```rust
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
    let text = serde_json::to_string_pretty(&BindingsFile { bindings: list.to_vec() })
        .map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// Windows and macOS file systems ignore case by default.
pub fn same_repo(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn new_id() -> String {
    format!("b{}", chrono::Local::now().timestamp_nanos_opt().unwrap_or_default())
}
```

- [ ] **Step 5: 实现 `repo.rs` 的纯函数（放在测试模块上方）**

```rust
use serde::Serialize;

/// The credential helper a binding names: Git Credential Manager on Windows, the keychain
/// helper on a Mac — the same stores `credential_args` in git.rs reads and writes.
pub const HELPER: &str = if cfg!(windows) { "manager" } else { "osxkeychain" };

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
    Some(RemoteUrl { protocol, user, host: host.to_ascii_lowercase(), path })
}
```

- [ ] **Step 6: 运行，确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 6 个测试 PASS。

- [ ] **Step 7: Commit**

```bash
git add src-tauri/src/git_binding src-tauri/src/lib.rs
git commit -m "feat(git): record repository bindings and read remote URLs"
```

---

### Task 3: 读写仓库配置（集成测试）

**Files:**
- Modify: `src-tauri/src/git_binding/repo.rs`、`src-tauri/src/git_binding/mod.rs`
- Create: `src-tauri/src/git_binding/tests.rs`

**Interfaces:**
- Consumes: Task 1 的 `ensure_git`、`hide_window`、`command_output_timeout`、`output_text`、`decode_command_bytes`、`command_error`；Task 2 的 `GitBinding`、`section`、`HELPER`
- Produces:
  - `repo::GitCmd { exe: PathBuf, env: Vec<(String, String)> }`，以及 `GitCmd::system() -> Result<GitCmd, String>`、`GitCmd::command(&self, repo: &Path, args: &[&str]) -> Command`、`GitCmd::output(&self, repo: &Path, args: &[&str]) -> Result<Output, String>`
  - `repo::repo_root(git: &GitCmd, dir: &Path) -> Result<String, String>`
  - `repo::LocalState { helpers: Vec<String>, username: Option<String> }`、`repo::read_state(git, repo: &Path, protocol, host) -> Result<LocalState, String>`、`repo::is_applied(state: &LocalState, account: &str) -> bool`
  - `repo::write(git, repo: &Path, b: &GitBinding) -> Result<(), String>`
  - `repo::remove(git, repo: &Path, b: &GitBinding) -> Result<(), String>`
  - `repo::write_identity(git, repo: &Path, id: &Identity) -> Result<(), String>`、`repo::clear_identity(git, repo: &Path, id: &Identity) -> Result<(), String>`
  - `repo::remotes(git, repo: &Path) -> Result<Vec<(String, String)>, String>`（名字，推送地址）
  - `repo::effective_account(git, repo: &Path, url: &str) -> Option<String>`
  - `tests::Sandbox`（测试用）：`Sandbox::new() -> Sandbox`、`.git() -> GitCmd`、`.repo(name: &str) -> PathBuf`、`.store() -> PathBuf`、`.local(repo, args) -> String`

- [ ] **Step 1: 写测试沙箱和失败的测试**

`mod.rs` 末尾加：

```rust
#[cfg(test)]
mod tests;
```

`tests.rs`：

```rust
use super::repo::{self, GitCmd};
use super::store::{GitBinding, Identity};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A temporary home for Git: its own global config holding the gh helper the way this
/// machine has it, no system config, and repositories under a temp folder.
pub(super) struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    pub(super) fn new() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("global.gitconfig"),
            "[credential \"https://github.com\"]\n\thelper =\n\thelper = !gh auth git-credential\n",
        )
        .unwrap();
        Sandbox { dir }
    }

    pub(super) fn git(&self) -> GitCmd {
        GitCmd {
            exe: PathBuf::from("git"),
            env: vec![
                ("GIT_CONFIG_GLOBAL".into(), self.dir.path().join("global.gitconfig").to_string_lossy().into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ],
        }
    }

    pub(super) fn store(&self) -> PathBuf {
        self.dir.path().join("git-bindings.json")
    }

    /// A new repository with an `origin` on GitHub and a `gitee` remote that names its user.
    pub(super) fn repo(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        self.local(&path, &["init", "-q"]);
        self.local(&path, &["remote", "add", "origin", "https://github.com/byteswalk/stacker.git"]);
        self.local(&path, &["remote", "add", "gitee", "https://shaxiong@gitee.com/shaxiong/stacker.git"]);
        path
    }

    /// Runs git in `repo` with the sandbox's config and returns stdout, untrimmed.
    pub(super) fn local(&self, repo: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo).args(args);
        for (key, value) in self.git().env {
            command.env(key, value);
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    }
}

pub(super) fn github(repo: &Path, account: &str, identity: bool) -> GitBinding {
    GitBinding {
        id: format!("id-{account}"),
        repo: repo.to_string_lossy().replace('\\', "/"),
        protocol: "https".into(),
        host: "github.com".into(),
        platform: "github".into(),
        account: account.into(),
        identity: identity.then(|| Identity { name: account.into(), email: format!("{account}@users.noreply.github.com") }),
        created_at: "2026-12-07T10:00:00+08:00".into(),
    }
}

#[test]
fn the_root_is_found_from_a_subfolder_and_a_plain_folder_is_refused() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("中文 项目");
    let sub = repo.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let root = repo::repo_root(&sandbox.git(), &sub).unwrap();
    assert!(root.ends_with("/中文 项目"), "{root}");
    assert!(!root.contains('\\'));
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(repo::repo_root(&sandbox.git(), plain.path()).unwrap_err(), "这个文件夹不是 Git 仓库。");
}

#[test]
fn a_binding_replaces_the_global_helper_in_its_repository_only() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let bound = sandbox.repo("bound");
    let other = sandbox.repo("other");
    repo::write(&git, &bound, &github(&bound, "byteswalk", true)).unwrap();

    let helpers = sandbox.local(&bound, &["config", "--local", "--get-all", "credential.https://github.com.helper"]);
    assert_eq!(helpers, format!("\n{}\n", repo::HELPER), "global gh helper must be cleared");
    assert_eq!(repo::effective_account(&git, &bound, "https://github.com/byteswalk/stacker.git").as_deref(), Some("byteswalk"));
    assert_eq!(sandbox.local(&bound, &["config", "user.name"]).trim(), "byteswalk");

    let untouched = sandbox.local(&other, &["config", "--get-all", "credential.https://github.com.helper"]);
    assert_eq!(untouched, "\n!gh auth git-credential\n");
    assert_eq!(repo::effective_account(&git, &other, "https://github.com/byteswalk/stacker.git"), None);
}

#[test]
fn a_user_in_the_remote_url_wins_over_config() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    assert_eq!(
        repo::effective_account(&sandbox.git(), &repo, "https://shaxiong@gitee.com/shaxiong/stacker.git").as_deref(),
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

    sandbox.local(&repo, &["config", "credential.https://github.com.username", "someone"]);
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
    sandbox.local(&repo, &["config", "credential.https://github.com.useHttpPath", "true"]);
    let binding = github(&repo, "byteswalk", true);
    repo::write(&git, &repo, &binding).unwrap();
    repo::remove(&git, &repo, &binding).unwrap();

    let config = std::fs::read_to_string(repo.join(".git").join("config")).unwrap();
    assert!(config.contains("autocrlf = input"), "{config}");
    assert!(config.contains("useHttpPath = true"), "the user's own key in the same section stays: {config}");
    assert!(!config.contains("manager") && !config.contains("osxkeychain"), "{config}");
    assert!(!config.contains("byteswalk"), "{config}");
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
    sandbox.local(&repo, &["config", "credential.https://github.com.username", "someone"]);
    sandbox.local(&repo, &["config", "user.name", "Someone Else"]);
    repo::remove(&git, &repo, &binding).unwrap();
    assert_eq!(sandbox.local(&repo, &["config", "credential.https://github.com.username"]).trim(), "someone");
    assert_eq!(sandbox.local(&repo, &["config", "user.name"]).trim(), "Someone Else");
}

#[test]
fn remotes_list_push_urls() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    sandbox.local(&repo, &["remote", "set-url", "--push", "origin", "https://github.com/byteswalk/push-only.git"]);
    let remotes = repo::remotes(&sandbox.git(), &repo).unwrap();
    assert_eq!(remotes, vec![
        ("gitee".to_string(), "https://shaxiong@gitee.com/shaxiong/stacker.git".to_string()),
        ("origin".to_string(), "https://github.com/byteswalk/push-only.git".to_string()),
    ]);
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 编译失败，提示 `GitCmd`、`repo_root`、`write` 等未定义。

- [ ] **Step 3: 在 `repo.rs` 里实现（放在 `parse_remote` 之后、测试之前）**

在文件顶部的 `use serde::Serialize;` 后补：

```rust
use super::store::{GitBinding, Identity};
use crate::git::{command_error, command_output_timeout, decode_command_bytes, hide_window, output_text};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;
```

实现：

```rust
/// Git with extra environment: none in the app, a sandboxed global config in tests.
pub struct GitCmd {
    pub exe: PathBuf,
    pub env: Vec<(String, String)>,
}

impl GitCmd {
    pub fn system() -> Result<GitCmd, String> {
        Ok(GitCmd { exe: crate::git::ensure_git()?, env: Vec::new() })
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
        if out.status.success() { Ok(()) } else { Err(command_error(failure, &out)) }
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
    let out = git.output(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    if !out.status.success() {
        return Err("这个文件夹不是 Git 仓库。".into());
    }
    let common = PathBuf::from(output_text(&out));
    let root = match common.file_name() {
        Some(name) if name.eq_ignore_ascii_case(".git") => common.parent().map(Path::to_path_buf).unwrap_or(common),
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

pub fn read_state(git: &GitCmd, repo: &Path, protocol: &str, host: &str) -> Result<LocalState, String> {
    let section = section(protocol, host);
    let out = git.output(repo, &["config", "--local", "--get-all", &format!("{section}.helper")])?;
    // Not trimmed: the first value is the empty reset line.
    let helpers = if out.status.success() {
        decode_command_bytes(&out.stdout).lines().map(str::to_string).collect()
    } else {
        Vec::new()
    };
    let username = git.get(repo, &["config", "--local", "--get", &format!("{section}.username")]);
    Ok(LocalState { helpers, username })
}

pub fn is_applied(state: &LocalState, account: &str) -> bool {
    state.helpers.len() == 2
        && state.helpers[0].is_empty()
        && state.helpers[1] == HELPER
        && state.username.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(account))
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
    git.run(repo, &["config", "--local", "--add", &helper, ""], "写入仓库配置失败")?;
    git.run(repo, &["config", "--local", "--add", &helper, HELPER], "写入仓库配置失败")?;
    git.run(repo, &["config", "--local", &format!("{section}.username"), &b.account], "写入仓库配置失败")?;
    if let Some(identity) = &b.identity {
        write_identity(git, repo, identity)?;
    }
    Ok(())
}

pub fn write_identity(git: &GitCmd, repo: &Path, identity: &Identity) -> Result<(), String> {
    git.run(repo, &["config", "--local", "user.name", &identity.name], "写入提交身份失败")?;
    git.run(repo, &["config", "--local", "user.email", &identity.email], "写入提交身份失败")
}

/// Takes out the identity only where it still holds the values Stacker wrote.
pub fn clear_identity(git: &GitCmd, repo: &Path, identity: &Identity) -> Result<(), String> {
    for (key, value) in [("user.name", &identity.name), ("user.email", &identity.email)] {
        if git.get(repo, &["config", "--local", "--get", key]).as_deref() == Some(value.as_str()) {
            unset_all(git, repo, key)?;
        }
    }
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
    remove_section_if_empty(git, repo, "user");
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
    let mut names: Vec<String> = output_text(&out).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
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
    git.get(repo, &["config", "--get-urlmatch", "credential.username", url])
}
```

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 全部 PASS（Task 2 的 6 个 + 本任务 8 个）。

如果 `removing_leaves_no_empty_section_behind` 失败：先用 `cat .git/config` 看残留，确认是不是 `--get-regexp` 的模式没匹配上（子段名大小写会保留，例如 `https://github.com`）。

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/git_binding
git commit -m "feat(git): write and undo an account binding in a repository's own config"
```

---

### Task 4: 绑定操作（替换、提交身份、列出）

**Files:**
- Create: `src-tauri/src/git_binding/ops.rs`
- Modify: `src-tauri/src/git_binding/mod.rs`（加 `pub(crate) mod ops;`）、`src-tauri/src/git_binding/tests.rs`

**Interfaces:**
- Consumes: Task 3 的 `GitCmd`、`repo::*`；`GitAccountProfile`（`crate::git::GitAccountProfile`，字段 `platform`、`username`、`display_name`、`email`、`base_url`）；Task 1 的 `profile_host`、`profile_protocol`
- Produces:
  - `ops::RemoteView { name, url, host: Option<String>, path: Option<String>, account: Option<String>, bound: bool }`
  - `ops::BindingView { #[serde(flatten)] binding: GitBinding, exists: bool, applied: bool, remotes: Vec<RemoteView> }`
  - `ops::add(git, store: &Path, dir: &Path, profile: &GitAccountProfile) -> Result<GitBinding, String>`
  - `ops::remove(git, store, id: &str) -> Result<(), String>`
  - `ops::reapply(git, store, id) -> Result<(), String>`
  - `ops::set_identity(git, store, id, profile) -> Result<(), String>`
  - `ops::remove_account(git, store, platform: &str, account: &str) -> Result<(), String>`
  - `ops::list(git, store) -> Vec<BindingView>`

- [ ] **Step 1: 在 `tests.rs` 末尾写失败的测试**

```rust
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
    let github = ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", true)).unwrap();
    let gitee = ops::add(&git, &sandbox.store(), &repo.join(".git"), &profile("gitee", "shaxiong", true)).unwrap();
    assert!(github.identity.is_some());
    assert!(gitee.identity.is_none(), "the first binding keeps the identity");
    assert_eq!(gitee.repo, github.repo);

    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 2);
    assert!(views.iter().all(|view| view.exists && view.applied));
    let origin = views[0].remotes.iter().find(|r| r.name == "origin").unwrap();
    assert_eq!((origin.account.as_deref(), origin.bound), (Some("byteswalk"), true));
    assert_eq!(sandbox.local(&repo, &["config", "user.name"]).trim(), "byteswalk");
}

#[test]
fn binding_the_same_host_again_replaces_the_account() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", true)).unwrap();
    let second = ops::add(&git, &sandbox.store(), &repo, &profile("github", "nexatunnel", true)).unwrap();
    assert!(second.identity.is_some(), "the replacement takes over the identity");
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].binding.account, "nexatunnel");
    assert_eq!(sandbox.local(&repo, &["config", "user.name"]).trim(), "nexatunnel");
    assert_eq!(sandbox.local(&repo, &["config", "--local", "--get-all", "credential.https://github.com.helper"]), format!("\n{}\n", repo::HELPER));
}

#[test]
fn the_identity_can_move_to_another_binding() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", true)).unwrap();
    let gitee = ops::add(&git, &sandbox.store(), &repo, &profile("gitee", "shaxiong", true)).unwrap();
    ops::set_identity(&git, &sandbox.store(), &gitee.id, &profile("gitee", "shaxiong", true)).unwrap();
    assert_eq!(sandbox.local(&repo, &["config", "user.name"]).trim(), "shaxiong");
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.iter().filter(|v| v.binding.identity.is_some()).count(), 1);
}

#[test]
fn an_account_without_identity_binds_credentials_only() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", false)).unwrap();
    assert!(binding.identity.is_none());
    assert_eq!(sandbox.local(&repo, &["config", "user.name"]), "");
    let err = ops::set_identity(&git, &sandbox.store(), &binding.id, &profile("github", "byteswalk", false)).unwrap_err();
    assert_eq!(err, "这个账号还没设置提交身份，请先在账号上设置。");
}

#[test]
fn reapply_restores_an_edited_binding() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("r");
    let binding = ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", false)).unwrap();
    sandbox.local(&repo, &["config", "credential.https://github.com.username", "someone"]);
    assert!(!ops::list(&git, &sandbox.store())[0].applied);
    ops::reapply(&git, &sandbox.store(), &binding.id).unwrap();
    assert!(ops::list(&git, &sandbox.store())[0].applied);
}

#[test]
fn a_deleted_repository_shows_as_missing_and_can_be_forgotten() {
    let sandbox = Sandbox::new();
    let git = sandbox.git();
    let repo = sandbox.repo("gone");
    let binding = ops::add(&git, &sandbox.store(), &repo, &profile("github", "byteswalk", true)).unwrap();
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
    ops::add(&git, &sandbox.store(), &a, &profile("github", "byteswalk", true)).unwrap();
    ops::add(&git, &sandbox.store(), &b, &profile("github", "byteswalk", true)).unwrap();
    ops::add(&git, &sandbox.store(), &b, &profile("gitee", "shaxiong", false)).unwrap();
    ops::remove_account(&git, &sandbox.store(), "github", "ByteSwalk").unwrap();
    let views = ops::list(&git, &sandbox.store());
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].binding.account, "shaxiong");
    assert_eq!(sandbox.local(&a, &["config", "--local", "--get-all", "credential.https://github.com.helper"]), "");
}

#[test]
fn a_plain_folder_is_refused_without_writing_anything() {
    let sandbox = Sandbox::new();
    let plain = tempfile::tempdir().unwrap();
    let err = ops::add(&sandbox.git(), &sandbox.store(), plain.path(), &profile("github", "byteswalk", true)).unwrap_err();
    assert_eq!(err, "这个文件夹不是 Git 仓库。");
    assert!(!sandbox.store().exists());
}
```

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 编译失败，`ops` 不存在。

- [ ] **Step 3: 实现 `ops.rs`**

```rust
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
    (!name.is_empty() && !email.is_empty()).then(|| Identity { name: name.into(), email: email.into() })
}

fn find(list: &[GitBinding], id: &str) -> Result<usize, String> {
    list.iter().position(|b| b.id == id).ok_or_else(|| "找不到这条绑定，请刷新后再试。".to_string())
}

pub fn add(git: &GitCmd, store_path: &Path, dir: &Path, profile: &GitAccountProfile) -> Result<GitBinding, String> {
    let repo = repo::repo_root(git, dir)?;
    let repo_path = Path::new(&repo);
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
    let takes_identity = replaced.as_ref().is_some_and(|old| old.identity.is_some())
        || !all.iter().any(|b| store::same_repo(&b.repo, &repo) && b.identity.is_some());

    let binding = GitBinding {
        id: store::new_id(),
        repo,
        protocol,
        host,
        platform: profile.platform.clone(),
        account: profile.username.clone(),
        identity: if takes_identity { identity_of(profile) } else { None },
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

pub fn set_identity(git: &GitCmd, store_path: &Path, id: &str, profile: &GitAccountProfile) -> Result<(), String> {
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
pub fn remove_account(git: &GitCmd, store_path: &Path, platform: &str, account: &str) -> Result<(), String> {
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
    if failures.is_empty() { Ok(()) } else { Err(failures.join("；")) }
}

pub fn list(git: &GitCmd, store_path: &Path) -> Vec<BindingView> {
    let all = store::load(store_path);
    all.iter()
        .map(|binding| {
            let repo_path = Path::new(&binding.repo);
            let exists = repo::repo_root(git, repo_path).is_ok();
            if !exists {
                return BindingView { binding: binding.clone(), exists, applied: false, remotes: Vec::new() };
            }
            let applied = repo::read_state(git, repo_path, &binding.protocol, &binding.host)
                .is_ok_and(|state| repo::is_applied(&state, &binding.account));
            let remotes = repo::remotes(git, repo_path)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, url)| {
                    let parsed = repo::parse_remote(&url);
                    let bound = parsed.as_ref().is_some_and(|remote| {
                        all.iter().any(|b| store::same_repo(&b.repo, &binding.repo) && b.host == remote.host && b.protocol == remote.protocol)
                    });
                    let account = parsed.as_ref().and_then(|_| repo::effective_account(git, repo_path, &url));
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
            BindingView { binding: binding.clone(), exists, applied, remotes }
        })
        .collect()
}
```

在 `mod.rs` 里 `pub(crate) mod repo;` 前面加 `pub(crate) mod ops;`。

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 全部 PASS。

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/git_binding
git commit -m "feat(git): bind, replace, unbind and list repository accounts"
```

---

### Task 5: 检查（令牌、账号、推送权限）

**Files:**
- Create: `src-tauri/src/git_binding/check.rs`
- Modify: `src-tauri/src/git_binding/mod.rs`（加 `pub(crate) mod check;`）

**Interfaces:**
- Consumes: Task 1 的 `command_output_with_input`、`verify_platform_token`、`verify_custom_service_token`、`saved_profile`、`profile_base_url`；Task 3、4 的 `repo::*`
- Produces:
  - `check::RemotePush { name: String, url: String, push: Option<bool> }`
  - `check::CheckReport { status: &'static str, message: String, login: Option<String>, remotes: Vec<RemotePush> }`，`status` 取值：`ok`、`no_push`、`changed`、`missing_repo`、`no_token`、`wrong_account`、`failed`
  - `check::run(git: &GitCmd, b: &GitBinding) -> CheckReport`
  - 纯函数：`check::credential_input(protocol, host) -> String`、`check::token_from_fill(stdout: &str) -> Option<String>`、`check::parse_push_permission(platform: &str, body: &str) -> Option<bool>`

- [ ] **Step 1: 在 `check.rs` 末尾写失败的测试**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_credential_request_names_only_protocol_and_host() {
        assert_eq!(credential_input("https", "github.com"), "protocol=https\nhost=github.com\n\n");
    }

    #[test]
    fn the_token_is_read_from_fill_output() {
        assert_eq!(token_from_fill("protocol=https\nhost=github.com\nusername=a\npassword=ghp_x\n").as_deref(), Some("ghp_x"));
        assert_eq!(token_from_fill("protocol=https\r\npassword=t\r\n").as_deref(), Some("t"));
        assert_eq!(token_from_fill("protocol=https\npassword=\n"), None);
        assert_eq!(token_from_fill(""), None);
    }

    #[test]
    fn push_permission_is_read_per_platform() {
        assert_eq!(parse_push_permission("github", r#"{"permissions":{"admin":false,"push":true}}"#), Some(true));
        assert_eq!(parse_push_permission("gitee", r#"{"permission":{"pull":true,"push":false}}"#), Some(false));
        assert_eq!(parse_push_permission("github", r#"{"name":"x"}"#), None);
        assert_eq!(parse_push_permission("custom:git.local", r#"{"permissions":{"push":true}}"#), None);
        assert_eq!(parse_push_permission("github", "not json"), None);
    }

    #[test]
    fn a_missing_repository_is_reported_before_anything_runs() {
        let sandbox = crate::git_binding::tests::Sandbox::new();
        let gone = sandbox.repo("gone");
        let binding = crate::git_binding::tests::github(&gone, "byteswalk", false);
        std::fs::remove_dir_all(&gone).unwrap();
        assert_eq!(run(&sandbox.git(), &binding).status, "missing_repo");
    }

    #[test]
    fn an_edited_binding_is_reported_as_changed() {
        let sandbox = crate::git_binding::tests::Sandbox::new();
        let git = sandbox.git();
        let repo_dir = sandbox.repo("r");
        let binding = crate::git_binding::tests::github(&repo_dir, "byteswalk", false);
        crate::git_binding::repo::write(&git, &repo_dir, &binding).unwrap();
        sandbox.local(&repo_dir, &["config", "credential.https://github.com.username", "someone"]);
        let report = run(&git, &binding);
        assert_eq!(report.status, "changed");
        assert!(report.message.contains("someone"), "{}", report.message);
    }
}
```

`tests.rs` 里的 `Sandbox`、它的方法和 `github` 现在是 `pub(super)`。把 `mod.rs` 里的 `mod tests;` 改成 `pub(crate) mod tests;`（仍在 `#[cfg(test)]` 下），并把这些 `pub(super)` 全部改成 `pub(crate)`，让 `check.rs` 能用。

- [ ] **Step 2: 运行，确认失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 编译失败，`check` 中的函数未定义。

- [ ] **Step 3: 实现（放在测试模块上方）**

```rust
use super::repo::{self, GitCmd};
use super::store::GitBinding;
use crate::git::{command_output_with_input, profile_base_url, saved_profile, verify_custom_service_token, verify_platform_token};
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
    pub status: &'static str,
    pub message: String,
    pub login: Option<String>,
    pub remotes: Vec<RemotePush>,
}

fn report(status: &'static str, message: impl Into<String>) -> CheckReport {
    CheckReport { status, message: message.into(), login: None, remotes: Vec::new() }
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
    command.env("GCM_INTERACTIVE", "never").env("GIT_TERMINAL_PROMPT", "0");
    let out = command_output_with_input(command, &credential_input(&b.protocol, &b.host), Duration::from_secs(20))?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(token_from_fill(&String::from_utf8_lossy(&out.stdout)))
}

/// The login the token belongs to; None when the service has no way to say.
fn token_login(b: &GitBinding, token: &str) -> Result<Option<String>, String> {
    match b.platform.as_str() {
        "github" | "gitee" => verify_platform_token(&b.platform, token).map(|user| Some(user.login)),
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
        "github" => (format!("https://api.github.com/repos/{path}"), format!("Bearer {token}")),
        "gitee" => (format!("https://gitee.com/api/v5/repos/{path}"), format!("token {token}")),
        _ => return None,
    };
    let agent = crate::agents::net::http()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(15))
        .build();
    let body = agent
        .get(&url)
        .set("Authorization", &authorization)
        .set("Accept", "application/json")
        .set("User-Agent", "Stacker")
        .call()
        .ok()?
        .into_string()
        .ok()?;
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
        let helpers = if state.helpers.is_empty() { "未设置".to_string() } else { state.helpers.iter().map(|h| if h.is_empty() { "（清空）" } else { h.as_str() }).collect::<Vec<_>>().join("、") };
        return report(
            "changed",
            format!("仓库里的设置已被改动：用户名 {}，凭据助手 {helpers}。可以重新应用。", state.username.as_deref().unwrap_or("未设置")),
        );
    }
    let token = match fill_token(git, b) {
        Ok(Some(token)) => token,
        Ok(None) => return report("no_token", format!("本机凭据里没有 {} 的令牌，请在 Stacker 里重新添加这个账号的令牌。", b.account)),
        Err(error) => return report("failed", error),
    };
    let login = match token_login(b, &token) {
        Ok(login) => login,
        Err(error) => return report("failed", error),
    };
    if let Some(login) = &login {
        if !login.eq_ignore_ascii_case(&b.account) {
            return CheckReport { login: Some(login.clone()), ..report("wrong_account", format!("取到的令牌属于 {login}，不是 {}。请重新添加 {} 的令牌。", b.account, b.account)) };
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
    let denied: Vec<&str> = remotes.iter().filter(|r| r.push == Some(false)).map(|r| r.name.as_str()).collect();
    let (status, message) = if !denied.is_empty() {
        ("no_push", format!("{} 对 {} 没有推送权限。", b.account, denied.join("、")))
    } else if !remotes.is_empty() && remotes.iter().all(|r| r.push == Some(true)) {
        ("ok", format!("{} 已认证，可推送。", b.account))
    } else {
        ("ok", format!("{} 已认证，推送权限未知。", b.account))
    };
    CheckReport { status, message, login, remotes }
}
```

- [ ] **Step 4: 运行，确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 全部 PASS。这些测试不联网：`missing_repo` 和 `changed` 会在取令牌之前返回。

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/git_binding
git commit -m "feat(git): check a repository binding's token, account and push permission"
```

---

### Task 6: 智能体说明和 Tauri 命令

**Files:**
- Create: `src-tauri/src/git_binding/note.rs`
- Modify: `src-tauri/src/git_binding/mod.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/git.rs`（`git_account_remove_token`）

**Interfaces:**
- Consumes: Task 4 的 `ops::*`、Task 5 的 `check::run`、Task 1 的 `resolve_account_profile`
- Produces（前端按这些名字和参数调用，参数名为 camelCase）：
  - `git_binding_list() -> Vec<BindingView>`
  - `git_binding_add(path: String, platform: String, username: String) -> Vec<BindingView>`
  - `git_binding_remove(id: String) -> Vec<BindingView>`
  - `git_binding_reapply(id: String) -> Vec<BindingView>`
  - `git_binding_set_identity(id: String) -> Vec<BindingView>`
  - `git_binding_check(id: String) -> CheckReport`
  - `git_binding_agent_note(repo: String) -> AgentNote { text: String, gh_hint: Option<String> }`
  - `note::NoteRemote { name: String, place: String, account: Option<String> }`、`note::build(remotes: &[NoteRemote], gh_account: Option<&str>) -> String`

- [ ] **Step 1: 在 `note.rs` 里写失败的测试**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn remotes() -> Vec<NoteRemote> {
        vec![
            NoteRemote { name: "gitee".into(), place: "gitee.com/shaxiong/stacker".into(), account: Some("shaxiong".into()) },
            NoteRemote { name: "origin".into(), place: "github.com/byteswalk/stacker".into(), account: Some("byteswalk".into()) },
            NoteRemote { name: "backup".into(), place: "git@host:x.git".into(), account: None },
        ]
    }

    #[test]
    fn the_note_lists_remotes_and_the_gh_form() {
        let text = build(&remotes(), Some("byteswalk"));
        assert_eq!(
            text,
            "本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch。\n\
             - gitee → gitee.com/shaxiong/stacker，账号 shaxiong\n\
             - origin → github.com/byteswalk/stacker，账号 byteswalk\n\
             - backup → git@host:x.git，未绑定，按这台机器的全局设置\n\
             需要 gh 命令（Release、PR）时，用 byteswalk 的令牌临时执行，不切换活动账号：\n\
             \x20 bash：GH_TOKEN=$(gh auth token --user byteswalk) gh release create ...\n\
             \x20 PowerShell：$env:GH_TOKEN = gh auth token --user byteswalk; gh release create ...; Remove-Item Env:GH_TOKEN\n"
        );
    }

    #[test]
    fn without_a_gh_account_the_gh_part_is_left_out() {
        let text = build(&remotes(), None);
        assert!(!text.contains("gh auth token"), "{text}");
        assert!(text.ends_with("未绑定，按这台机器的全局设置\n"), "{text}");
    }
}
```

- [ ] **Step 2: 运行，确认失败**

先在 `mod.rs` 加 `pub(crate) mod note;`。

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding::note`
Expected: 编译失败，`build` 未定义。

- [ ] **Step 3: 实现 `note.rs`（放在测试上方）**

```rust
pub struct NoteRemote {
    pub name: String,
    /// `host/owner/repo` for HTTP(S) remotes, the URL as written otherwise.
    pub place: String,
    pub account: Option<String>,
}

/// Text to paste to an agent working in the repository. `gh_account` is a GitHub account
/// gh is signed in to, so `gh auth token --user` can lend its token without switching.
pub fn build(remotes: &[NoteRemote], gh_account: Option<&str>) -> String {
    let mut text = String::from("本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch。\n");
    for remote in remotes {
        match &remote.account {
            Some(account) => text.push_str(&format!("- {} → {}，账号 {account}\n", remote.name, remote.place)),
            None => text.push_str(&format!("- {} → {}，未绑定，按这台机器的全局设置\n", remote.name, remote.place)),
        }
    }
    if let Some(account) = gh_account {
        text.push_str(&format!("需要 gh 命令（Release、PR）时，用 {account} 的令牌临时执行，不切换活动账号：\n"));
        text.push_str(&format!("  bash：GH_TOKEN=$(gh auth token --user {account}) gh release create ...\n"));
        text.push_str(&format!("  PowerShell：$env:GH_TOKEN = gh auth token --user {account}; gh release create ...; Remove-Item Env:GH_TOKEN\n"));
    }
    text
}
```

- [ ] **Step 4: 在 `mod.rs` 写命令**

`mod.rs` 完整内容：

```rust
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

async fn blocking<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job).await.map_err(|e| e.to_string())?
}

fn listed(git: &GitCmd) -> Vec<BindingView> {
    ops::list(git, &store::default_path())
}

#[tauri::command]
pub async fn git_binding_list() -> Result<Vec<BindingView>, String> {
    blocking(|| Ok(listed(&GitCmd::system()?))).await
}

#[tauri::command]
pub async fn git_binding_add(path: String, platform: String, username: String) -> Result<Vec<BindingView>, String> {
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
        let binding = store::load(&store::default_path())
            .into_iter()
            .find(|b| b.id == id)
            .ok_or("找不到这条绑定，请刷新后再试。")?;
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
        let binding = store::load(&store::default_path())
            .into_iter()
            .find(|b| b.id == id)
            .ok_or("找不到这条绑定，请刷新后再试。")?;
        Ok(check::run(&git, &binding))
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
    crate::git::command_output_timeout(command, Duration::from_secs(10)).is_ok_and(|out| out.status.success())
}

#[tauri::command]
pub async fn git_binding_agent_note(repo: String) -> Result<AgentNote, String> {
    blocking(move || {
        let git = GitCmd::system()?;
        let views: Vec<BindingView> = listed(&git).into_iter().filter(|v| store::same_repo(&v.binding.repo, &repo)).collect();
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
                account: if remote.bound { remote.account.clone() } else { None },
            })
            .collect();
        let github = views.iter().find(|v| v.binding.platform == "github").map(|v| v.binding.account.clone());
        let (gh_account, gh_hint) = match github {
            Some(account) if gh_has_account(&account) => (Some(account), None),
            Some(account) => (None, Some(format!("gh 里没有 {account}，说明里省略了 gh 的写法。需要的话先执行 gh auth login 加上这个账号。"))),
            None => (None, None),
        };
        Ok(AgentNote { text: note::build(&remotes, gh_account.as_deref()), gh_hint })
    })
    .await
}
```

- [ ] **Step 5: 注册命令**

`src-tauri/src/lib.rs`，在 `git::git_clear_proxy,` 后加：

```rust
            git_binding::git_binding_list,
            git_binding::git_binding_add,
            git_binding::git_binding_remove,
            git_binding::git_binding_reapply,
            git_binding::git_binding_set_identity,
            git_binding::git_binding_check,
            git_binding::git_binding_agent_note,
```

- [ ] **Step 6: 删除账号时一并解绑**

`src-tauri/src/git.rs` 的 `git_account_remove_token`：在 `let username = normalize_account_username(&platform, &username)?;` 之后、`let saved_profile = ...` 之前插入：

```rust
        // Bindings name the account in repositories' own config; take them out while the
        // account is still known, so no repository is left pointing at a removed token.
        crate::git_binding::ops::remove_account(
            &crate::git_binding::repo::GitCmd::system()?,
            &crate::git_binding::store::default_path(),
            &platform,
            &username,
        )?;
```

- [ ] **Step 7: 运行测试和编译检查**

Run: `cargo test --manifest-path src-tauri/Cargo.toml git_binding`
Expected: 全部 PASS。

Run: `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`
Expected: 无警告（Task 1 留下的 dead_code 此时应该已经消失）。

- [ ] **Step 8: Commit**

```bash
git add src-tauri/src/git_binding src-tauri/src/lib.rs src-tauri/src/git.rs
git commit -m "feat(git): commands for repository bindings and the note for agents"
```

---

### Task 7: 前端接口和纯函数

**Files:**
- Create: `src/features/git/api.ts`、`src/features/git/api.test.ts`

**Interfaces:**
- Consumes: Task 6 的命令名和返回结构
- Produces:
  - 类型 `Identity`、`RemoteView`、`BindingView`、`CheckStatus`、`CheckReport`、`AgentNote`、`RepoGroup = { repo: string; items: BindingView[] }`
  - `listBindings()`、`addBinding(path, platform, username)`、`removeBinding(id)`、`reapplyBinding(id)`、`setBindingIdentity(id)`（这五个都返回 `Promise<BindingView[]>`）
  - `checkBinding(id): Promise<CheckReport>`、`agentNote(repo): Promise<AgentNote>`
  - `groupByRepo(list: BindingView[]): RepoGroup[]`
  - `checkTone(status: CheckStatus): "g" | "w" | "r"`
  - `remoteLine(remote: RemoteView): string`

- [ ] **Step 1: 写失败的测试 `api.test.ts`**

```ts
import { describe, expect, it } from "vitest";
import { checkTone, groupByRepo, remoteLine, type BindingView } from "./api";

const view = (id: string, repo: string, platform = "github", account = "byteswalk"): BindingView => ({
  id, repo, protocol: "https", host: platform === "github" ? "github.com" : "gitee.com", platform, account,
  identity: null, created_at: "2026-12-07T10:00:00+08:00", exists: true, applied: true, remotes: [],
});

describe("binding helpers", () => {
  it("groups bindings by repository, ignoring case, in first-seen order", () => {
    const groups = groupByRepo([view("1", "D:/a"), view("2", "D:/b"), view("3", "d:/A", "gitee", "shaxiong")]);
    expect(groups.map((g) => [g.repo, g.items.map((i) => i.id)])).toEqual([["D:/a", ["1", "3"]], ["D:/b", ["2"]]]);
  });

  it("colours check results by how serious they are", () => {
    expect(checkTone("ok")).toBe("g");
    expect(checkTone("changed")).toBe("w");
    expect(checkTone("missing_repo")).toBe("w");
    expect(checkTone("no_push")).toBe("r");
    expect(checkTone("no_token")).toBe("r");
    expect(checkTone("wrong_account")).toBe("r");
    expect(checkTone("failed")).toBe("r");
  });

  it("says which account each remote pushes as", () => {
    expect(remoteLine({ name: "origin", url: "https://github.com/a/b.git", host: "github.com", path: "a/b", account: "byteswalk", bound: true }))
      .toBe("推送到 origin（github.com）→ byteswalk");
    expect(remoteLine({ name: "up", url: "https://github.com/x/y.git", host: "github.com", path: "x/y", account: null, bound: false }))
      .toBe("推送到 up（github.com）→ 未绑定，走全局（GitHub 为 gh 当前账号）");
    expect(remoteLine({ name: "ssh", url: "git@github.com:a/b.git", host: null, path: null, account: null, bound: false }))
      .toBe("推送到 ssh（SSH 或本地地址，不受绑定影响）");
  });
});
```

- [ ] **Step 2: 运行，确认失败**

Run: `npm test -- src/features/git/api.test.ts`
Expected: FAIL，提示找不到 `./api`。

- [ ] **Step 3: 实现 `api.ts`**

```ts
import { invoke } from "../../invoke";

export type Identity = { name: string; email: string };
export type RemoteView = { name: string; url: string; host?: string | null; path?: string | null; account?: string | null; bound: boolean };
export type BindingView = {
  id: string; repo: string; protocol: string; host: string; platform: string; account: string;
  identity?: Identity | null; created_at: string; exists: boolean; applied: boolean; remotes: RemoteView[];
};
export type CheckStatus = "ok" | "no_push" | "changed" | "missing_repo" | "no_token" | "wrong_account" | "failed";
export type CheckReport = { status: CheckStatus; message: string; login?: string | null; remotes: { name: string; url: string; push?: boolean | null }[] };
export type AgentNote = { text: string; gh_hint?: string | null };
export type RepoGroup = { repo: string; items: BindingView[] };

export const listBindings = () => invoke<BindingView[]>("git_binding_list");
export const addBinding = (path: string, platform: string, username: string) => invoke<BindingView[]>("git_binding_add", { path, platform, username });
export const removeBinding = (id: string) => invoke<BindingView[]>("git_binding_remove", { id });
export const reapplyBinding = (id: string) => invoke<BindingView[]>("git_binding_reapply", { id });
export const setBindingIdentity = (id: string) => invoke<BindingView[]>("git_binding_set_identity", { id });
export const checkBinding = (id: string) => invoke<CheckReport>("git_binding_check", { id });
export const agentNote = (repo: string) => invoke<AgentNote>("git_binding_agent_note", { repo });

export function groupByRepo(list: BindingView[]): RepoGroup[] {
  const groups: RepoGroup[] = [];
  for (const item of list) {
    const group = groups.find((g) => g.repo.toLowerCase() === item.repo.toLowerCase());
    if (group) group.items.push(item);
    else groups.push({ repo: item.repo, items: [item] });
  }
  return groups;
}

export function checkTone(status: CheckStatus): "g" | "w" | "r" {
  if (status === "ok") return "g";
  if (status === "changed" || status === "missing_repo") return "w";
  return "r";
}

export function remoteLine(remote: RemoteView): string {
  if (!remote.host) return `推送到 ${remote.name}（SSH 或本地地址，不受绑定影响）`;
  const who = remote.bound && remote.account ? remote.account : "未绑定，走全局（GitHub 为 gh 当前账号）";
  return `推送到 ${remote.name}（${remote.host}）→ ${who}`;
}
```

- [ ] **Step 4: 运行，确认通过**

Run: `npm test -- src/features/git/api.test.ts`
Expected: 3 个测试 PASS。

- [ ] **Step 5: Commit**

```bash
git add src/features/git
git commit -m "feat(git): frontend calls and helpers for repository bindings"
```

---

### Task 8: 「仓库绑定」区块

**Files:**
- Create: `src/features/git/Bindings.tsx`、`src/features/git/Bindings.test.tsx`

**Interfaces:**
- Consumes: Task 7 的全部导出；`../../ui` 的 `useToast`、`ToastProvider`、`ToastHost`、`ConfirmModal`
- Produces: `export function Bindings(props: { refreshKey: number; busy: boolean }): JSX.Element`

- [ ] **Step 1: 写失败的测试 `Bindings.test.tsx`**

```tsx
// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import { ToastHost, ToastProvider } from "../../ui";
import { Bindings } from "./Bindings";
import type { BindingView } from "./api";

vi.mock("../../invoke", () => ({ invoke: vi.fn(), reportFrontendWarning: vi.fn(), reportFrontendError: vi.fn() }));

let host: HTMLDivElement;
let root: Root;
const writeText = vi.fn(async () => undefined);

const bound: BindingView = {
  id: "b1", repo: "D:/Projects/rust/envswitch", protocol: "https", host: "github.com", platform: "github", account: "byteswalk",
  identity: { name: "byteswalk", email: "b@x" }, created_at: "2026-12-07T10:00:00+08:00", exists: true, applied: true,
  remotes: [
    { name: "gitee", url: "https://shaxiong@gitee.com/shaxiong/stacker.git", host: "gitee.com", path: "shaxiong/stacker", account: "shaxiong", bound: false },
    { name: "origin", url: "https://github.com/byteswalk/stacker.git", host: "github.com", path: "byteswalk/stacker", account: "byteswalk", bound: true },
  ],
};

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(navigator, { clipboard: { writeText } });
  vi.clearAllMocks();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); });

const render = () => act(async () => root.render(<ToastProvider><Bindings refreshKey={0} busy={false} /><ToastHost /></ToastProvider>));
const button = (label: string) => [...document.body.querySelectorAll("button")].find((b) => b.textContent?.includes(label))!;

describe("Bindings", () => {
  it("says so when nothing is bound", async () => {
    vi.mocked(invoke).mockResolvedValue([]);
    await render();
    expect(host.textContent).toContain("还没有绑定仓库");
  });

  it("lists each remote with the account it pushes as", async () => {
    vi.mocked(invoke).mockResolvedValue([bound]);
    await render();
    expect(host.textContent).toContain("D:/Projects/rust/envswitch");
    expect(host.textContent).toContain("推送到 origin（github.com）→ byteswalk");
    expect(host.textContent).toContain("推送到 gitee（gitee.com）→ 未绑定");
    expect(host.textContent).toContain("提交身份");
  });

  it("shows the check result under the binding", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "git_binding_check" ? { status: "no_token", message: "本机凭据里没有 byteswalk 的令牌", remotes: [] } : [bound]);
    await render();
    await act(async () => button("检查").click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_check", { id: "b1" });
    const result = host.querySelector(".binding-check")!;
    expect(result.textContent).toContain("本机凭据里没有 byteswalk 的令牌");
    expect(result.className).toContain("r");
  });

  it("offers to reapply an edited binding and to forget a missing repository", async () => {
    vi.mocked(invoke).mockResolvedValue([{ ...bound, applied: false }, { ...bound, id: "b2", repo: "D:/gone", exists: false, remotes: [] }]);
    await render();
    expect(button("重新应用")).toBeTruthy();
    expect(button("移除记录")).toBeTruthy();
  });

  it("copies the note for agents", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "git_binding_agent_note" ? { text: "本仓库的 Git 账号已由 Stacker 绑定", gh_hint: null } : [bound]);
    await render();
    await act(async () => button("复制说明给智能体").click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_agent_note", { repo: "D:/Projects/rust/envswitch" });
    expect(writeText).toHaveBeenCalledWith("本仓库的 Git 账号已由 Stacker 绑定");
  });

  it("asks before unbinding and then unbinds", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) => (command === "git_binding_remove" ? [] : [bound]));
    await render();
    await act(async () => button("解绑").click());
    await act(async () => button("确认解绑").click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_remove", { id: "b1" });
    expect(host.textContent).toContain("还没有绑定仓库");
  });
});
```

- [ ] **Step 2: 运行，确认失败**

Run: `npm test -- src/features/git/Bindings.test.tsx`
Expected: FAIL，提示找不到 `./Bindings`。

- [ ] **Step 3: 实现 `Bindings.tsx`**

先看 `src/ui` 里 `ConfirmModal` 的属性（`Git.tsx:885` 有用法：`title`、`icon`、`danger`、`busy`、`message`、`confirmLabel`、`onConfirm`、`onClose`），照着用。

```tsx
import { useCallback, useEffect, useState } from "react";
import { ConfirmModal, useToast } from "../../ui";
import {
  agentNote, checkBinding, checkTone, groupByRepo, listBindings, reapplyBinding, remoteLine, removeBinding, setBindingIdentity,
  type BindingView, type CheckReport,
} from "./api";

function platformLabel(platform: string) {
  if (platform === "github") return "GitHub";
  if (platform === "gitee") return "Gitee";
  return platform.replace(/^custom:/, "");
}

export function Bindings({ refreshKey, busy }: { refreshKey: number; busy: boolean }) {
  const toast = useToast();
  const [list, setList] = useState<BindingView[] | null>(null);
  const [reports, setReports] = useState<Record<string, CheckReport | "running">>({});
  const [working, setWorking] = useState(false);
  const [unbinding, setUnbinding] = useState<BindingView | null>(null);

  const load = useCallback(async () => {
    try { setList(await listBindings()); } catch (error) { toast("读取仓库绑定失败：" + error, "err"); setList([]); }
  }, [toast]);
  useEffect(() => { void load(); }, [load, refreshKey]);

  async function runAction(run: () => Promise<BindingView[]>, done: string) {
    setWorking(true);
    try { setList(await run()); setReports({}); toast(done, "ok"); }
    catch (error) { toast(String(error), "err"); }
    finally { setWorking(false); }
  }

  async function check(id: string) {
    setReports((r) => ({ ...r, [id]: "running" }));
    try { const report = await checkBinding(id); setReports((r) => ({ ...r, [id]: report })); }
    catch (error) { setReports((r) => ({ ...r, [id]: { status: "failed", message: String(error), remotes: [] } })); }
  }

  async function copyNote(repo: string) {
    try {
      const note = await agentNote(repo);
      await navigator.clipboard.writeText(note.text);
      toast(note.gh_hint ? `已复制。${note.gh_hint}` : "已复制，粘贴给智能体即可", note.gh_hint ? "warn" : "ok");
    } catch (error) { toast("复制说明失败：" + error, "err"); }
  }

  const disabled = busy || working;
  const groups = groupByRepo(list ?? []);

  return <>
    <div className="grouphd" style={{ marginTop: 18 }}>
      <span className="gt"><i className="ti ti-link" /> 仓库绑定 <span className="cnt">{groups.length} 个仓库</span></span>
    </div>
    <div className="seclead">绑定写在仓库自己的 .git/config 里：在这个仓库里，任何终端和智能体推送都用绑定的账号，不需要 gh auth switch。</div>
    {list === null ? null : groups.length === 0 ? (
      <div className="empty"><div className="ei"><i className="ti ti-link" /></div><div className="eh">还没有绑定仓库</div><div className="ed">在上面的账号上点「绑定到仓库」，选择项目文件夹。</div></div>
    ) : groups.map((group) => (
      <div className="gitacc git-binding" key={group.repo}>
        <div className="gitacc-main">
          <span className="av st"><i className="ti ti-folder" /></span>
          <div className="mt"><div className="t"><span className="mono">{group.repo}</span></div></div>
          <div className="gitacc-acts">
            <button className="gh sm" disabled={disabled || !group.items.some((i) => i.exists)} onClick={() => copyNote(group.repo)}><i className="ti ti-copy" /> 复制说明给智能体</button>
          </div>
        </div>
        {group.items[0].exists && <div className="s dim">{group.items[0].remotes.map((remote) => <div key={remote.name}>{remoteLine(remote)}</div>)}</div>}
        {group.items.map((item) => {
          const report = reports[item.id];
          return <div className="srcrow" key={item.id}>
            <div className="mt">
              <div className="t">
                {platformLabel(item.platform)} · {item.account}
                {!item.exists ? <span className="bd w">仓库已删除或移动</span>
                  : !item.applied ? <span className="bd w">配置被改动</span>
                  : <span className="bd g">已绑定</span>}
                {item.identity && <span className="bd b" title={`${item.identity.name} <${item.identity.email}>`}>提交身份</span>}
              </div>
              {report === "running" && <div className="s dim">检查中…</div>}
              {report && report !== "running" && <div className={`s binding-check ${checkTone(report.status)}`}>{report.message}</div>}
            </div>
            {item.exists && <button className="gh sm" disabled={disabled || report === "running"} onClick={() => check(item.id)}><i className="ti ti-stethoscope" /> 检查</button>}
            {item.exists && !item.applied && <button className="gh sm" disabled={disabled} onClick={() => runAction(() => reapplyBinding(item.id), "已重新应用")}><i className="ti ti-refresh" /> 重新应用</button>}
            {item.exists && !item.identity && <button className="gh sm" disabled={disabled} title="用这个账号的提交身份提交" onClick={() => runAction(() => setBindingIdentity(item.id), "已设为这个仓库的提交身份")}><i className="ti ti-id" /> 设为提交身份</button>}
            {item.exists
              ? <button className="gh sm danger" disabled={disabled} onClick={() => setUnbinding(item)}><i className="ti ti-unlink" /> 解绑</button>
              : <button className="gh sm" disabled={disabled} onClick={() => runAction(() => removeBinding(item.id), "已移除记录")}><i className="ti ti-trash" /> 移除记录</button>}
          </div>;
        })}
      </div>
    ))}
    {unbinding && <ConfirmModal title="解绑仓库" icon="ti-unlink" danger busy={working}
      message={<>将从 <b>{unbinding.repo}</b> 的 .git/config 里移除 {platformLabel(unbinding.platform)} · {unbinding.account} 的绑定。之后这个仓库推送时按这台机器的全局设置。</>}
      confirmLabel="确认解绑"
      onConfirm={async () => { const target = unbinding; setUnbinding(null); await runAction(() => removeBinding(target.id), "已解绑"); }}
      onClose={() => setUnbinding(null)} />}
  </>;
}
```

如果 `useToast` 的第二个参数不接受 `"warn"`，改用它支持的提醒级别（看 `src/ui` 里 toast 的类型定义），测试里不断言级别。

- [ ] **Step 4: 运行测试和类型检查**

Run: `npm test -- src/features/git`
Expected: 全部 PASS。

Run: `npm run typecheck`
Expected: 无错误。

- [ ] **Step 5: Commit**

```bash
git add src/features/git
git commit -m "feat(git): repository bindings section with check, reapply, identity and agent note"
```

---

### Task 9: 接入 Git 页

**Files:**
- Modify: `src/pages/Git.tsx`

**Interfaces:**
- Consumes: Task 7 的 `addBinding`、`listBindings`；Task 8 的 `Bindings`

- [ ] **Step 1: 引入和状态**

在 imports 末尾加：

```tsx
import { Bindings } from "../features/git/Bindings";
import { addBinding, listBindings } from "../features/git/api";
```

在 `const [accounts, setAccounts] = ...` 之后加：

```tsx
  const [bindingsKey, setBindingsKey] = useState(0);
  const [removeBindings, setRemoveBindings] = useState<string[]>([]);
```

- [ ] **Step 2: 「绑定到仓库」动作**

在 `setAccountGlobal` 函数后面加：

```tsx
  async function bindAccountToRepo(account: GitAccountProfile) {
    const picked = await open({ directory: true, title: `选择要绑定到 ${account.username} 的仓库文件夹` });
    if (typeof picked !== "string") return;
    try {
      await runBusy({ title: "绑定仓库" }, async () => {
        await addBinding(picked, account.platform, account.username);
      });
      setBindingsKey((key) => key + 1);
      toast(`已把 ${accountPlatformName(account)} · ${account.username} 绑定到这个仓库`, "ok");
    } catch (error) {
      failed("绑定仓库", error);
    }
  }
```

- [ ] **Step 3: 账号行按钮和「设为全局」说明**

把 `设为全局` 那一行替换为下面两行：

```tsx
            <button className="pr sm soft" disabled={busy || !accountReady} title={!accountReady ? credentialBadge.detail : "写进仓库自己的 .git/config：在这个仓库里推送都用这个账号"} onClick={() => bindAccountToRepo(account)}><i className="ti ti-link" /> 绑定到仓库</button>
            <button className="gh sm" disabled={busy || !accountReady} title={!accountReady ? credentialBadge.detail : account.platform === "github" ? "GitHub 的全局凭据由 gh 管理，此按钮只设置提交身份；推送账号请用「绑定到仓库」" : "写入普通终端默认提交身份和该平台默认 HTTPS 账号"} onClick={() => setAccountGlobal(account)}><i className="ti ti-user-check" /> 设为全局</button>
```

- [ ] **Step 4: 放置区块**

在 `<div className="grouphd" style={{ marginTop: 18 }}><span className="gt"><i className="ti ti-world-bolt" /> Git 代理` 这一行之前插入：

```tsx
      <Bindings refreshKey={bindingsKey} busy={busy} />
```

- [ ] **Step 5: 删除账号时说明会一并解绑**

找到 `onClick={() => setRemoveAccount(account)}`，改成：

```tsx
onClick={async () => {
  const bound = await listBindings().catch(() => []);
  setRemoveBindings(bound.filter((b) => b.platform === account.platform && b.account.toLowerCase() === account.username.toLowerCase()).map((b) => b.repo));
  setRemoveAccount(account);
}}
```

把删除确认框的 `message` 改成：

```tsx
message={<>将从本机移除 <b>{accountPlatformName(removeAccount)} · {removeAccount.username}</b> 的安全凭据。该操作不会删除远程仓库。{removeBindings.length > 0 && <><br />它绑定的 {removeBindings.length} 个仓库会一并解绑：{removeBindings.join("、")}</>}</>}
```

在 `confirmRemoveAccount` 成功分支里（`await invoke("git_account_remove_token", ...)` 之后）加 `setBindingsKey((key) => key + 1);`。

- [ ] **Step 6: 类型检查和全部前端测试**

Run: `npm run typecheck`
Expected: 无错误。

Run: `npm test`
Expected: 全部 PASS。

- [ ] **Step 7: 在开发版里看一眼**

用终端标签 `run_in_terminal` 启动 `npm run tauri dev`（不要用 preview_start）。打开 Git 页，确认：
- 账号行有「绑定到仓库」；
- 下面有「仓库绑定」区块，空状态文字正确；
- 内容距边缘 15px。

截一张图留证，然后停掉 dev。

- [ ] **Step 8: Commit**

```bash
git add src/pages/Git.tsx
git commit -m "feat(git): bind an account to a repository from the Git page"
```

---

### Task 10: 真机验证

**Files:** 无代码改动；发现问题就回到对应任务修。

- [ ] **Step 1: 本机 envswitch 仓库**

1. 确认 gh 活动账号是 nexatunnel：`gh auth status`。
2. 在开发版 Git 页：byteswalk「绑定到仓库」，选 `D:\Projects\rust\envswitch`；shaxiong 同样绑定。
3. 看 `.git/config`：两个 `[credential "…"]` 段，每段各有两行 helper 和一行 username；`[user]` 是 byteswalk 的身份。
4. 点两条绑定的「检查」：都应显示「已认证，可推送」。
5. 复制说明给智能体：内容和 spec 第 5 节一致，含 gh 的两种写法。
6. 不切换 gh，执行 `git push --dry-run origin main` 和 `git push --dry-run gitee main`：两边都认证通过。真实推送等用户说推送时再做。
7. 手动改 username，点检查：显示「配置被改动」；点「重新应用」后恢复。
8. 绑定保留，不解绑（用户要的就是这个状态）。

- [ ] **Step 2: VM 103**

按 [[vm-cdp-testing]] 的步骤：先确认用户空闲，打 `-Revision r92` 安装包（打包前先问用户），装到 VM 上。

用一个测试仓库走一遍：绑定、检查、复制说明、解绑。确认解绑后 `.git/config` 里只剩用户自己的配置。

- [ ] **Step 3: Mac**

同步代码到 `ssh mac`，跑 `cargo test --manifest-path src-tauri/Cargo.toml git_binding`：全部通过，`HELPER` 为 `osxkeychain`。

- [ ] **Step 4: 收尾**

删掉验证中产生的临时仓库和安装包。在 `memory` 里更新 numbered-builds（最后一次 r92）。

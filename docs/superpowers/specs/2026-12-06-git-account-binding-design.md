# Git 账号绑定到仓库和目录 · 设计

日期：2026-12-06

## 背景

同一台机器上有多个 GitHub 账号时，智能体（Claude Code、Codex 等）在仓库里提交、推送用的是「全局账号」。每换一个项目，就得先 `gh auth switch`，忘了就推不上去，或者推到别的账号下。

本机实测（2026-12-06）：

- 全局 `.gitconfig` 把 `https://github.com` 的凭据交给 `gh auth git-credential`。它只给 gh 当前活动账号的令牌：请求里写明用户名是 byteswalk 时，它什么都不给。所以只能靠 `gh auth switch`。
- Gitee 从来不用切换。原因是远程地址里带了 `shaxiong@`，Git 自带的凭据管理器 GCM 会按用户名取对应账号的令牌。
- Stacker 添加 GitHub、Gitee 账号时，令牌本来就存进了 GCM，`git-credential-manager github list` 能列出 byteswalk。
- 在仓库配置里写上「github.com 的凭据由 GCM 提供、用户名 byteswalk」后，即使 gh 活动账号是 nexatunnel，`git push --dry-run` 也以 byteswalk 认证通过。
- 现有的「设为全局」只写了全局 `credential.https://github.com.username`。GitHub 的凭据助手是 gh，它不看这个用户名，所以这个按钮对 GitHub 实际不起作用。

## 目标

- 账号可以绑定到一个仓库，或一个目录（目录下所有仓库）。在绑定范围内，任何终端、任何智能体执行 git 提交、推送、拉取，都用绑定的账号和提交身份，不再依赖全局账号，也不需要 `gh auth switch`。
- 能看出每个仓库的每个远程会用哪个账号，并能一键检查。
- 智能体要用 `gh`（建 Release、PR）时，有一段可以照抄的、不切换账号的写法。

## 不做

- 不做 SSH。
- 不改现有的令牌存储方式：令牌仍只放在 GCM（Windows）或钥匙串（Mac），Stacker 自己的文件里没有令牌。
- 不改用户全局 `.gitconfig` 里已有的凭据助手设置，包括 gh 那一行；只追加目录规则。
- 不替 gh 做按目录切换。gh 不读 git 配置，这件事交给第 5 节的说明。

## 1. 写什么配置

一次绑定 = 一个账号 + 一个范围（仓库或目录）。对账号所在的主机（如 `https://github.com`、`https://gitee.com`、自建服务的地址）写入：

```ini
[credential "https://github.com"]
	helper =
	helper = manager          ; Mac 上是 osxkeychain，与现有 credential_args 一致
	username = byteswalk
[user]
	name = byteswalk
	email = byteswalk@users.noreply.github.com
```

- `helper =` 这一空行会清空前面所有配置文件里为这个主机设的凭据助手，包括全局的 gh，之后只剩 GCM。
- 范围外的仓库不受影响。2026-12-06 已用临时目录验证：目录内只剩 GCM，目录外仍是 gh。
- 提交身份（user.name、user.email）取自账号的身份设置。账号没有设身份时，只写凭据部分，并在界面提示「提交身份未设置」。

### 绑定仓库

上面几项直接写进仓库的 `.git/config`（`git config --local`）。仓库级配置最后读取，所以优先于任何目录规则。

### 绑定目录

- 规则内容写进 Stacker 自己的文件：`%APPDATA%\stacker\git-rules\<id>.gitconfig`，Mac 上是 `~/Library/Application Support/stacker/git-rules/`。
- 在全局 `.gitconfig` 末尾追加一条：

  ```ini
  [includeIf "gitdir/i:D:/Projects/rust/"]
  	path = C:/Users/<用户>/AppData/Roaming/stacker/git-rules/<id>.gitconfig
  ```

  - 路径统一用正斜杠，并以 `/` 结尾，表示「这个目录及其下所有仓库」。
  - 两个平台都用 `gitdir/i`（不区分大小写）：Windows 和 macOS 默认的文件系统都不区分大小写。
- 修改全局 `.gitconfig` 前先用 `backup.rs` 备份，和现有改全局配置的做法一致。
- 目录规则可以嵌套：内层目录的规则写在外层之后才会生效，所以 Stacker 按目录从浅到深的顺序排列这些 includeIf。

## 2. 记录

- `%APPDATA%\stacker\git-bindings.json` 记录每条绑定：`{ id, scope: "repo" | "dir", path, platform, account, created_at }`。
- 这只是 Stacker 的索引。真正生效的是 git 配置本身，用户手动改了配置时以 git 为准，见第 3 节的检查。

## 3. 显示和检查

在 Git 页加一个「绑定」区块，按仓库或目录列出每条绑定。展开后，对仓库里的每个远程显示「推送到 origin（github.com）→ byteswalk」：
- 读取方式：在仓库目录执行 `git config --get-urlmatch credential.username <远程地址>`，加上凭据助手列表。
- 结果反映 git 的实际情况，包括用户手动改过的配置。

「检查」按钮对每个远程：

1. 在仓库目录执行 `git credential fill`，设 `GCM_INTERACTIVE=never`，避免弹窗。取到的令牌只在后端使用，不返回给前端，也不写日志。
2. 用平台接口读这个令牌属于谁（GitHub `GET /user`、Gitee `GET /v5/user`、自建服务沿用 `verify_custom_service_token`），确认就是绑定的账号。
3. 用平台接口查这个账号对该仓库有没有推送权限（GitHub `GET /repos/{owner}/{repo}` 的 `permissions.push`；Gitee 的仓库接口；读不到时只报「已认证，权限未知」）。

检查结果：

- 通过：显示账号和「可推送」。
- 凭据助手被覆盖：比如之后又执行了 `gh auth setup-git`，在 includeIf 之后追加了 gh。此时显示「这条规则被后面的配置覆盖」，并给出「重新应用」按钮，把 includeIf 移到全局配置末尾。
- GCM 里没有这个账号的令牌：提示去 Stacker 里给该账号保存令牌。
- 令牌属于别的账号、无推送权限、令牌过期：各自说清原因。

## 4. 解绑和账号删除

- 解绑仓库：从 `.git/config` 删除第 1 节写入的那几项（`--unset-all`，只删 Stacker 写的那些键），其他配置不动。
- 解绑目录：删除全局 `.gitconfig` 里对应的 includeIf，以及规则文件。
- 删除账号时，如果它还有绑定，先列出这些绑定并一并解绑。

## 5. 给智能体的说明

绑定的仓库或目录可以「复制提交推送说明」，生成一段文字给智能体，例如：

```text
本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch。
- origin → github.com/byteswalk/stacker，账号 byteswalk
- gitee → gitee.com/shaxiong/stacker，账号 shaxiong
需要 gh 命令（Release、PR）时，用 byteswalk 的令牌临时执行，不切换活动账号：
  GH_TOKEN=$(gh auth token --user byteswalk) gh release create ...
```

- 只提供复制，不自动写进项目文件：项目说明文件可能会被提交到仓库，写不写、写哪里由用户决定。
- `gh auth token --user` 需要 gh 2.40 及以上（本机是 2.96，已验证可用）。gh 里没有这个账号时，说明里省略 gh 这部分，并在界面提示用 `gh auth login` 加上这个账号。

## 6. 界面

- 账号行增加「绑定到仓库或目录…」。选择文件夹后：
  - 有 `.git` 的按仓库绑定；
  - 没有 `.git` 的按目录绑定；
  - 有 `.git` 的文件夹也可以手动改成按目录绑定，用于一个仓库下还有子仓库的情况。
- 新增「绑定」区块，在 Git 页账号列表下方：列出绑定，每条有展开（远程与账号）、检查、复制说明、解绑。
- 「设为全局」保留。对 GitHub 账号，旁边说明「GitHub 的全局凭据由 gh 管理，此按钮只设置提交身份；推送账号请用绑定」。不改它的行为，避免动到用户的全局 gh 配置。

## 7. 代码结构

- 新文件 `src-tauri/src/git_binding.rs`。`git.rs` 已有 3500 多行，不再往里加。
  - 纯函数（便于测试）：
    - 生成仓库配置要写的键值；
    - 生成目录规则文件内容；
    - 规范化 includeIf 的路径（正斜杠、结尾 `/`、Windows 加 `/i`）；
    - includeIf 按目录深度排序。
  - 命令：
    - `git_binding_list`
    - `git_binding_add(scope, path, platform, account)`
    - `git_binding_remove(id)`
    - `git_binding_check(id)`（返回每个远程的账号和检查结果）
    - `git_binding_agent_note(id)`
  - 复用 `git.rs` 已有的 `resolve_account_profile`、`credential_args`、`verify_platform_token`、`verify_custom_service_token`，需要的改成 `pub(crate)`。
- 前端：新组件 `src/features/git/Bindings.tsx`，以及 `Git.tsx` 里的绑定入口。Git.tsx 目前没有测试，新组件单独写测试。

## 8. 测试

- **Rust 单元测试：** 覆盖上面的纯函数，包括路径带空格、中文、盘符大小写、末尾斜杠、嵌套目录排序。
- **Rust 集成测试：** 用 `GIT_CONFIG_GLOBAL` 指向临时文件，避免碰用户的真实全局配置。在临时目录建仓库后：
  - 绑定目录：`git config --get-urlmatch credential.username` 返回绑定账号，凭据助手只剩 manager；目录外不受影响。
  - 绑定仓库：仓库配置优先于目录规则。
  - 解绑：只删 Stacker 写的键，用户自己的配置原样保留。
  - 全局配置里 includeIf 之后又追加了 gh 助手：检查能识别为「被覆盖」。
- **前端测试：** 绑定区块的显示、检查结果的各种状态、复制说明。
- **真机验证：**
  - 本机把 envswitch 仓库所在目录绑定到 byteswalk，gh 活动账号保持 nexatunnel，真实推送一次到 GitHub 和 Gitee。
  - VM 上用一个测试账号走一遍绑定、检查、解绑。
  - Mac 上跑 Rust 测试，确认 osxkeychain 的写法。

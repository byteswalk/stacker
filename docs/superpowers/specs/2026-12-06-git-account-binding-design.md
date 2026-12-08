# Git 账号绑定到仓库 · 设计

日期：2026-12-06（2026-12-07 修订：去掉目录绑定，只做仓库绑定）

## 背景

同一台机器上有多个 GitHub 账号时，智能体（Claude Code、Codex 等）在仓库里提交、推送用的是「全局账号」。每换一个项目，就得先 `gh auth switch`，忘了就推不上去，或者推到别的账号下。

本机实测（2026-12-06）：

- 全局 `.gitconfig` 把 `https://github.com` 的凭据交给 `gh auth git-credential`。它只给 gh 当前活动账号的令牌：请求里写明用户名是 byteswalk 时，它什么都不给。所以只能靠 `gh auth switch`。
- Gitee 从来不用切换。原因是远程地址里带了 `shaxiong@`，Git 自带的凭据管理器 GCM 会按用户名取对应账号的令牌。
- Stacker 添加 GitHub、Gitee 账号时，令牌本来就存进了 GCM，`git-credential-manager github list` 能列出 byteswalk。
- 在仓库配置里写上「github.com 的凭据由 GCM 提供、用户名 byteswalk」后，即使 gh 活动账号是 nexatunnel，`git push --dry-run` 也以 byteswalk 认证通过。
- 现有的「设为全局」只写了全局 `credential.https://github.com.username`。GitHub 的凭据助手是 gh，它不看这个用户名，所以这个按钮对 GitHub 实际不起作用。

## 目标

- 账号可以绑定到一个仓库。绑定写在仓库自己的 `.git/config` 里，在这个仓库内，任何终端、任何智能体执行 git 提交、推送、拉取，都用绑定的账号和提交身份，不再依赖全局账号，也不需要 `gh auth switch`。
- 能看出每个仓库的每个远程会用哪个账号，并能一键检查。
- 智能体要用 `gh`（建 Release、PR）时，有一段可以照抄的、不切换账号的写法。

## 不做

- 不做 SSH。
- 不做目录绑定（includeIf）：规则分散在全局配置里，嵌套、覆盖关系难看清。每个仓库自己的 `.git/config` 最直观、最灵活。
- 不改现有的令牌存储方式：令牌仍只放在 GCM（Windows）或钥匙串（Mac），Stacker 自己的文件里没有令牌。
- 不碰用户全局 `.gitconfig`，包括 gh 那一行。
- 不替 gh 做按仓库切换。gh 不读 git 配置，这件事交给第 5 节的说明。

## 1. 写什么配置

一次绑定 = 一个账号 + 一个仓库。对账号所在的主机（如 `https://github.com`、`https://gitee.com`、自建服务的地址），用 `git config --local` 写进仓库的 `.git/config`：

```ini
[credential "https://github.com"]
	helper =
	helper = manager          ; Mac 上是 osxkeychain，与现有 credential_args 一致
	username = byteswalk
[user]
	name = byteswalk
	email = byteswalk@users.noreply.github.com
```

- `helper =` 这一空行会清空前面所有配置文件（系统、全局）里为这个主机设的凭据助手，包括全局的 gh，之后只剩 GCM。仓库配置最后读取，所以全局配置之后怎么改都盖不过它。
- 只影响这个仓库。`.git/config` 不会被提交，换机器、重新 clone 需要重新绑定。
- 一个仓库可以绑多个账号，只要主机不同（如 origin 推 GitHub 用 byteswalk，gitee 推 Gitee 用 shaxiong）。同一主机只能绑一个账号，再绑会替换并提示。
- 提交身份（user.name、user.email）取自账号的身份设置。一个仓库只有一个提交身份：绑多个账号时，用第一个绑定（或用户在界面指定）的账号的身份。账号没有设身份时，只写凭据部分，并在界面提示「提交身份未设置」。
- 在 git worktree 里绑定时，写入的是主仓库共享的配置，所有工作树一起生效；界面按主仓库显示。

## 2. 记录

- `%APPDATA%\stacker\git-bindings.json`（Mac 上是 `~/Library/Application Support/stacker/`）记录每条绑定：`{ id, repo, host, platform, account, identity, created_at }`。`identity` 表示这条绑定是否负责写提交身份。
- 这只是 Stacker 的索引，方便列出。真正生效的是仓库配置本身：用户手动改了配置、或仓库被删、被移动时以 git 为准，见第 3 节的检查。

## 3. 显示和检查

在 Git 页加一个「仓库绑定」区块，按仓库列出绑定。展开后，对仓库里的每个远程显示「推送到 origin（github.com）→ byteswalk」：
- 读取方式：在仓库目录执行 `git config --get-urlmatch credential.username <远程地址>`，以及 `git config --get-all --show-origin credential.<主机>.helper`。
- 结果反映 git 的实际情况，包括用户手动改过的配置；没绑定的远程显示「未绑定，走全局（gh 当前账号）」。

「检查」按钮对每个远程：

1. 在仓库目录执行 `git credential fill`，设 `GCM_INTERACTIVE=never`，避免弹窗。取到的令牌只在后端使用，不返回给前端，也不写日志。
2. 用平台接口读这个令牌属于谁（GitHub `GET /user`、Gitee `GET /v5/user`、自建服务沿用 `verify_custom_service_token`），确认就是绑定的账号。
3. 用平台接口查这个账号对该仓库有没有推送权限（GitHub `GET /repos/{owner}/{repo}` 的 `permissions.push`；Gitee 的仓库接口；读不到时只报「已认证，权限未知」）。

检查结果：

- 通过：显示账号和「可推送」。
- 配置被改动：仓库里的凭据助手或用户名已不是 Stacker 写的值。显示实际值，给出「重新应用」按钮。
- 仓库不存在或已移动：提示，并提供「移除这条记录」。
- GCM 里没有这个账号的令牌：提示去 Stacker 里给该账号保存令牌。
- 令牌属于别的账号、无推送权限、令牌过期：各自说清原因。

## 4. 解绑和账号删除

- 解绑：从 `.git/config` 删除第 1 节写入的那几项（只删 Stacker 写的那些键，且值与记录一致时才删），其他配置不动。删完后 `[credential "…"]` 段为空时一并删掉空段。
- 删除账号时，如果它还有绑定，先列出这些绑定并一并解绑。

## 5. 给智能体的说明

绑定的仓库可以「复制提交推送说明」，生成一段文字给智能体，例如：

```text
本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch 或 gh auth login。
- origin → github.com/byteswalk/stacker，账号 byteswalk
- gitee → gitee.com/shaxiong/stacker，账号 shaxiong
需要 gh 命令（Release、PR）时，在仓库目录里从 Git 取 byteswalk 的令牌，只给这一条命令用：
  bash：GH_TOKEN=$(printf 'protocol=https\nhost=github.com\n\n' | git credential fill | sed -n 's/^password=//p') gh release create ...
  PowerShell：$env:GH_TOKEN = ("ignore=1","protocol=https","host=github.com","" | git credential fill | Select-String '^password=(.+)').Matches[0].Groups[1].Value; gh release create ...; Remove-Item Env:GH_TOKEN
```

- 只提供复制，不自动写进项目文件：项目说明文件可能会被提交到仓库，写不写、写哪里由用户决定。
- gh 的令牌从仓库自己的凭据绑定里取（`git credential fill`），gh 不用登录任何账号，活动账号也不变。
- PowerShell 写法的第一行 `ignore=1` 用来吸收 Windows PowerShell 管道开头的 BOM，Git 会忽略不认识的键。

## 6. 界面

- 账号行增加「绑定到仓库…」。选择文件夹后检查它是不是 git 仓库（`git rev-parse --git-common-dir`），不是就提示，不写任何东西。
- 新增「仓库绑定」区块，在 Git 页账号列表下方：列出绑定，每条有展开（远程与账号）、检查、复制说明、解绑。
- 「设为全局」保留。对 GitHub 账号，旁边说明「GitHub 的全局凭据由 gh 管理，此按钮只设置提交身份；推送账号请用仓库绑定」。不改它的行为，避免动到用户的全局 gh 配置。

## 7. 代码结构

- 新文件 `src-tauri/src/git_binding.rs`。`git.rs` 已有 3500 多行，不再往里加。
  - 纯函数（便于测试）：
    - 生成仓库配置要写的键值；
    - 从远程地址解析主机和 owner/repo；
    - 判断仓库现有配置是否与记录一致。
  - 命令：
    - `git_binding_list`
    - `git_binding_add(repo, platform, account)`
    - `git_binding_remove(id)`
    - `git_binding_check(id)`（返回每个远程的账号和检查结果）
    - `git_binding_agent_note(repo)`
  - 复用 `git.rs` 已有的 `resolve_account_profile`、`credential_args`、`verify_platform_token`、`verify_custom_service_token`，需要的改成 `pub(crate)`。
- 前端：新组件 `src/features/git/Bindings.tsx`，以及 `Git.tsx` 里的绑定入口。Git.tsx 目前没有测试，新组件单独写测试。

## 8. 测试

- **Rust 单元测试：** 覆盖上面的纯函数，包括路径带空格、中文，HTTPS 远程带用户名、带端口、自建服务地址。
- **Rust 集成测试：** 用 `GIT_CONFIG_GLOBAL` 指向一个含 gh 助手的临时文件，避免碰用户的真实全局配置。在临时目录建仓库后：
  - 绑定：`git config --get-urlmatch credential.username` 返回绑定账号，凭据助手只剩 manager；另一个未绑定的仓库仍是 gh。
  - 同一仓库绑两个主机，各自生效；同主机再绑会替换。
  - 解绑：只删 Stacker 写的键，用户自己的配置原样保留。
  - 用户手动改了用户名：检查识别为「配置被改动」。
- **前端测试：** 绑定区块的显示、检查结果的各种状态、复制说明。
- **真机验证：**
  - 本机把 envswitch 仓库的 GitHub 绑到 byteswalk、Gitee 绑到 shaxiong，gh 活动账号保持 nexatunnel，真实推送一次到两边。
  - VM 上用一个测试账号走一遍绑定、检查、解绑。
  - Mac 上跑 Rust 测试，确认 osxkeychain 的写法。

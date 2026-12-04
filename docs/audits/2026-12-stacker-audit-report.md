# Stacker (`envswitch`) 全方位只读深度审计报告

> **审计基准**：仓库 `d:\Projects\rust\envswitch`（项目名 `stacker` v0.3.6，Git Commit `cf5a9b5536cff1f39e541ed78098cc9416c9e534`）。本次审计严格遵循只读约束，未修改任何业务源码或配置文件，所有结论均基于源码走查与只读静态检查工具的客观输出。
>
> **审计维度**：`code-review-and-quality`、`find-bugs`、`sharp-edges`、`security-review`、`web-design-guidelines`、`ux-heuristics`。

---

## 1. 审计总览

### 1.1 覆盖的平台 / 模块清单与技术栈

| 平台 / 子项目 | 路径 | 核心技术栈 | 覆盖模块 |
|---|---|---|---|
| **Desktop Backend** | `src-tauri/` | Rust 2021 + Tauri 2.11 + SQLite (`rusqlite`) + Argon2id / XChaCha20-Poly1305 + Win32/DPAPI/UAC + macOS Keychain/Updater | 系统环境变量与提权助手 (`winadmin.rs`, `env.rs`)、会话迁移 (`sessions/transfer.rs`)、终端启动器 (`installer.rs`, `git.rs`)、Key Vault (`vault/*`)、磁盘空间分析 (`space_analysis/*`, `elevated.rs`)、macOS 适配 (`macos/*`)、更新器 (`update.rs`)、AI 配置 (`ai_config.rs`)、Native Messaging Host (`webchat/*`) |
| **Desktop Frontend** | `src/` | React 19 + TypeScript 6 + Vite 8 + 自定义 CSS (`styles.css`) | Key Vault UI (`features/vault/*`)、磁盘清理 Store (`features/space-analysis/cleanupStore.ts`)、生态版本管理 (`pages/Java.tsx`, `pages/Node.tsx`, `VersionManager.tsx`)、IPC 封装与日志脱敏 (`invoke.ts`) |
| **Browser Extension** | `extension/` | Chrome/Edge Manifest V3 + React + Ant Design 6 + IndexedDB (`idb`) + Native Messaging | Service Worker (`background.ts`)、全站登录填充与捕获 (`logins/*`)、管理页与删除弹窗 (`ui/manage/*`)、弹出页 (`ui/popup/*`) |

### 1.2 只读静态检查命令及结果摘要

| 检查命令 | 退出码 | 结果摘要 |
|---|---:|---|
| `npm run lint` (`eslint .`) | 0 | 通过，0 告警 |
| `npm run typecheck` (`tsc -b --pretty false`) | 0 | 通过，0 类型错误 |
| `npm run check:i18n` | 0 | 通过（5850 条翻译完整覆盖） |
| `npm run check:release-metadata` | 0 | 通过（v0.3.6 元数据一致） |
| `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings` | 0 | 通过，0 警告 |
| `cargo audit --file src-tauri/Cargo.lock --no-fetch --json` | 1 | **25 项安全漏洞**（另 10 unmaintained / 14 unsound / 2 yanked），含运行期直达依赖 `rustls 0.23.40`、`rustls-webpki 0.103.13`、`webpki-roots 1.0.8`、`libsqlite3-sys 0.36.0`、`curve25519-dalek 4.1.3`、`zip 2.4.2` |
| `npm audit --registry=https://registry.npmjs.org --json` | 1 | **28 项漏洞**（3 critical, 6 high, 19 moderate），主要集中在构建与测试工具链（`vite`、`vitest`、`tinypool`、`cross-spawn`、`tar`、`undici`、`brace-expansion`、`zod`） |
| 前端/扩展 DOM XSS 汇点扫描（`dangerouslySetInnerHTML`/`innerHTML`/`eval`） | 0 | 仅测试夹具 `extension/src/logins/logins.test.ts:13` 使用 `innerHTML`，业务代码无直接 DOM XSS 汇点 |

### 1.3「平台 × 严重级别（P0/P1/P2/P3）」问题统计表

> 注：每一项问题仅归入最主要的一个平台/跨端类别，避免重复计数。

| 平台 / 模块 | P0（阻断/高危） | P1（严重） | P2（中等） | P3（建议） | 合计 |
|---|---:|---:|---:|---:|---:|
| Desktop Backend (`src-tauri/`) | 2 | 6 | 2 | 1 | 11 |
| Desktop Frontend (`src/`) | 0 | 2 | 0 | 1 | 3 |
| Browser Extension (`extension/`) | 0 | 2 | 2 | 0 | 4 |
| 跨端联动（Backend + Frontend / Extension） | 0 | 2 | 4 | 0 | 6 |
| **合计（去重核验后）** | **2** | **12** | **8** | **2** | **24** |

### 1.4 全局系统性 / 跨平台共性问题总结

1. **信任边界校验缺口（提权文件 / 外部压缩包 / Shell 拼接）**：`winadmin.rs`（P0）、`sessions/transfer.rs`（P0）与 `installer.rs`（P1）均存在“只校验部分分支或部分字段而放过其余入口”的共性缺陷，极易演变为本地提权、任意文件写入或命令注入。
2. **运行期第三方依赖存在已知 CVE**：`src-tauri/Cargo.lock` 中 TLS 栈（`rustls` + `rustls-webpki` + `webpki-roots`）、SQLite（`libsqlite3-sys`）与签名/压缩库（`curve25519-dalek`、`zip`）落后于安全补丁版本。
3. **Windows / macOS 跨平台安全与体验不一致**：macOS 缺失锁屏自动锁库（`guard.rs`）、恢复密钥与保管库落盘缺 `0o600` 权限、登录 Shell 子进程管道存在死锁（`shell_env.rs`），且桌面前端与浏览器扩展多处硬编码“Windows 凭据管理器”。
4. **异步状态机、并发防重入与无障碍细节薄弱**：`cleanupStore.ts`、`DeleteDialog.tsx`、`manage/App.tsx` 与 `logins/content.ts` 存在双击重入、过期响应覆盖、异常未收敛或定时竞态；多处自定义点击控件与纯图标按钮缺少键盘可达性及语义标签。

---

## 2. 分维度 & 分平台问题明细

### P0（阻断 / 高危）

---

### [SEC-001] UAC 提权助手 `winadmin` 请求文件可被篡改导致本地提权（HKLM Path / WinHTTP / 环境变量劫持）
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — 系统环境变量提权助手
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P0**
- **精确位置**：`src-tauri/src/winadmin.rs:60-81`、`src-tauri/src/winadmin.rs:222-265`（`setenv_allowed`, `apply_from_file`）、`src-tauri/src/env.rs:1112-1165`（`set_default`）
- **问题现象与触发路径**：
  1. 普通权限 Stacker 向 `%TEMP%\stacker\syssetenv-{token}.json` 写入提权请求并弹出 UAC 对话框。
  2. 在用户点击「是」之前的时间窗口内，同用户任意低权限进程可覆写该 JSON 文件（保留原 `token`）。
  3. 篡改者可将 `kind` 改为 `"node"`/`"java"` 并将 `path` 指向攻击者目录，使 `apply_from_file` 走 `else` 分支调用 `env::set_default(Hive::System, ...)`，将恶意目录前置到 HKLM 系统 `Path`（完全绕过 `setenv_allowed`）；或通过 `__setenv:` 写入未列入黑名单的高危变量（如 `COR_PROFILER`、`DOTNET_STARTUP_HOOKS`、`NODE_OPTIONS`、`JAVA_TOOL_OPTIONS`）；或通过 `__winhttp:set:` 劫持全机 WinHTTP 代理。
- **根因分析**：`apply_from_file` 未校验传入的 `file` 必须规范化等于 `%TEMP%\stacker\syssetenv-{token}.json` 且缺少请求过期校验；`setenv_allowed` 采用不完整黑名单且仅覆盖 `__setenv:` 分支，未对 `set_default`、`__clear_sdk:` 与 `__winhttp:set:` 做严格校验。
- **修复建议**：
  1. 校验 `file` 规范化后严格等于 `req_file(token)`，并在请求结构中增加 `created_at_ms` 强制短过期窗口（≤ 2 分钟）。
  2. `set_default` 分支校验 `kind` 属于受支持的 SDK 白名单，且 `path` 下存在对应真实可执行文件（如 `node.exe`、`bin\java.exe`），拒绝公共可写目录；将 `setenv_allowed` 改为严格白名单（仅允许 Stacker 管理的 SDK 环境变量与 `Path` 删减）。
  3. `__winhttp:set:` 严格校验 `host:port` 合法格式，禁止注入附加参数。
  4. **边界注意**：确保正常的系统级 Node/Java/Python/Go 切换、环境变量清理和系统代理同步不受白名单阻断。
- **验收标准**：新增单元测试验证 `apply_from_file` 拒绝非预期文件路径、伪造 `kind="node"` 指向任意目录、`__setenv:` 写入 `NODE_OPTIONS`/`COR_PROFILER` 及非法 WinHTTP 参数；正常系统级 SDK 切换与代理设置测试全部通过。

---

### [SEC-002] 会话迁移包导入存在 Zip Slip 任意文件写入漏洞
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — 会话跨机迁移导入
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P0**
- **精确位置**：`src-tauri/src/sessions/transfer.rs:798-844`（`read_manifest`, `entry_to`, `safe_join`）、`src-tauri/src/sessions/transfer.rs:1351-1388`（`import` Claude 分支）
- **问题现象与触发路径**：
  1. 攻击者构造恶意会话迁移 `.zip`，在 `manifest.json` 中放置一条 `agent: "claude"` 的会话，将 `session.id` 设为绝对路径（如 `C:\Users\<victim>\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup` 或 `/Users/<victim>/.ssh`）或相对穿越路径（如 `../../../../...`），并在 `files` 中放置 `role: "side"`、`relative: "payload.cmd"`（或 `authorized_keys`）的条目。
  2. 受害者导入该迁移包时，`import()` 第 1358–1365 行执行 `folder.join(&session.id)` 后再调用 `safe_join(&base, &file.relative)`。
  3. Rust 中 `Path::join` 遇到绝对路径会直接丢弃左侧 `folder`，遇到 `..` 会向上穿越目录；而 `safe_join(&base, &file.relative)` 仅校验 `file.relative`，不校验 `base` 与 `session.id`。随后第 1378 行 `entry_to(&mut archive, &file.entry, &dest)` 自动 `create_dir_all` 并写出恶意文件，实现任意目录新文件写入（可直达开机自启目录实现代码执行）。
- **根因分析**：将不可信压缩包 `manifest.json` 中的 `session.id` 直接用于文件系统路径拼接，缺少单段标识符校验与目标根目录边界断言。
- **修复建议**：
  1. 新增 `valid_session_id(id: &str) -> bool`（仅允许单路径段，拒绝空串、`.`、`..`、`/`、`\`、`:` 及控制字符），在 `import()` 处理每条 Codex/Claude 会话前强制校验。
  2. 在 `side` 分支使用 `safe_join(&folder, &session.id)` 构造 `base`，并在写入前验证 `dest` 仍位于 `claude_root` 目录树下且不经过符号链接/Junction。
  3. 同步对第 1332、1385 行拼入 `resume` 提示命令的 `session.id` 与 `cwd` 做安全校验或转义，避免用户误复制恶意命令。
- **验收标准**：在 `transfer.rs` 新增单测：构造 `session.id = "../../outside"` 与 `session.id = "<abs_temp_dir>"` 的恶意迁移包调用 `import()`，确认目标外部目录不产生任何文件且返回错误或被安全跳过。

---

### P1（严重）

---

### [SEC-003] Windows `cmd.exe` 终端启动器存在命令注入风险
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — 终端启动器（Git 账号终端 / 生态验证终端）
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P1**
- **精确位置**：`src-tauri/src/installer.rs:912-940`（`launch_shell_titled`）、`src-tauri/src/installer.rs:1258-1295`（`open_scoped_shell_with_intro`）、`src-tauri/src/installer.rs:1310-1329`（`validate_scoped_shell_values`）、`src-tauri/src/git.rs:606-621`（`git_account_open_shell`）
- **问题现象与触发路径**：
  1. 用户配置含 `"` 或 `&` 的自定义 Git 服务名/显示名（如 `A&B` 或 `x"&calc&rem `），或在路径包含 `&` 的合法 Windows 目录（如 `D:\Projects\R&D`）中打开 CMD 作用域终端。
  2. `open_scoped_shell_with_intro` 第 1259–1272 行直接将未转义的 `value`、`title`、`cwd` 拼接为 `set "{key}={value}" && title {title} && cd /d "{cwd}"` 交给 `cmd.exe /c start <title> cmd.exe /k <joined>` 执行；`validate_scoped_shell_values` 仅检查 `char::is_control`，未拦截 `"`, `&`, `|`, `<`, `>`, `%`, `^`。
  3. 触发任意命令注入或目录切换失败。此外，`gitbash` 分支第 1283 行 `format!("printf '\\033]0;{}\\007'", title.replace('\'', ""))` 将 `title` 直接作为 `printf` 格式串而非 `%s` 参数，含 `%` 时解析异常。
- **根因分析**：通过 `cmd.exe /k` 命令行字符串拼接传递环境变量与工作目录，而非利用子进程环境与工作目录继承机制；`printf` 格式串未隔离参数。
- **修复建议**：
  1. 在 `open_scoped_shell_with_intro` 的 `cmd` 分支改为通过 `command.envs(environment.iter().cloned())` 传递环境变量、`command.current_dir(&cwd)` 设置工作目录，不再将 `value` 或 `cwd` 拼入 `cmd.exe /k` 字符串；对 `title` 做 `cmd_echo_escape` 并拒绝 `"` 与 `%`。
  2. `launch_shell_titled` 的 `cmd` 分支同步使用 `current_dir` 与转义后的 `title`。
  3. `gitbash` 分支第 1283 行改为 `format!("printf '\\033]0;%s\\007' {}", sh_quote(title))`（与第 845 行保持一致）。
- **验收标准**：新增单测验证含 `&`、`"`、`%` 的工作目录或自定义 Git 服务名下打开 CMD / Git Bash 不会执行注入命令且能正确进入目标目录。

---

### [SEC-004] 跨端网站登录自动填充忽略协议与端口，存在 HTTP 降级窃密风险
- **所属平台 / 模块**：跨端联动（Desktop Backend + Browser Extension）— 网站登录填充
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P1**
- **精确位置**：`src-tauri/src/vault/logins.rs:46-60`、`src-tauri/src/vault/logins.rs:140-161`（`host_of`, `same_site`, `matches`, `password_for`）、`extension/src/logins/messages.ts:39-48`、`extension/src/logins/background.ts:5-102`
- **问题现象与触发路径**：用户在 `https://example.com` 保存登录凭据并启用「允许填充」后，访问被中间人劫持/降级的明文 `http://example.com` 时，插件仍展示候选填充列表并在点击后把原 HTTPS 密码填入明文 HTTP 表单。
- **根因分析**：前后端的站点归一化函数（`host_of`、`siteOf`）均丢弃 `scheme` 与 `port`；`LOGIN_MATCHES` 包含 `"http://*/*"`，且后端 `matches`/`password_for` 未阻止 `https` 凭据降级填充到 `http://` 页面。
- **修复建议**：在 `Fillable` 索引中保存 `scheme`（及非默认端口）；`matches` 与 `password_for` 强制约束 `https` 保存的凭据不得匹配 `http://` 页面，仅明确以 `http://` 保存的条目（如本地/内网服务）可匹配同协议。
- **验收标准**：Rust 与扩展单测验证 `https://example.com` 保存的凭据在查询 `http://example.com` 时返回空/`None`，而 `https://sub.example.com` 仍正常匹配。

---

### [SEC-005] `EntryEditor` 复制已查看/编辑的保密字段绕过安全剪贴板
- **所属平台 / 模块**：Desktop Frontend (`src/`) — Key Vault 条目编辑器
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P1**
- **精确位置**：`src/features/vault/EntryEditor.tsx:132-142`（`copyField`）
- **问题现象与触发路径**：用户在条目编辑弹窗中点击眼睛图标 reveal 保密字段（或新输入保密字段）后点击复制，代码落入 `else` 分支直接调用 `navigator.clipboard.writeText(field.value)`，绕过系统防剪贴板历史/防云同步标记及 30 秒自动清空机制，导致明文密钥残留在系统剪贴板历史（如 Windows `Win+V`）中且锁库时不清空。
- **根因分析**：`copyField` 仅在字段未读取态（`field.saved && field.original === null && field.value === ""`）才调用后端 `vaultApi.copy`，未将所有 `field.secret === true` 路径收口到后端安全剪贴板。
- **修复建议**：后端新增 Tauri 命令 `vault_copy_secret(value: String)`（要求保管库处于解锁态，内部使用 `Zeroizing` 并复用 `clipboard::copy_secret`），前端 `EntryEditor` 对所有 `field.secret === true` 的字段统一走该命令。
- **验收标准**：在编辑器中 reveal 或新建保密字段后点击复制，触发「30 秒后自动清除剪贴板」提示；Windows `Win+V` 历史不记录明文，且手动锁库后剪贴板立即清空。

---

### [SEC-006] 磁盘文件/目录移除的保护路径检查可被 `..`、`\\?\` 或父目录符号链接绕过
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — 磁盘空间分析文件删除
- **维度 & 严重级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/space_analysis/file_removal.rs:52-66`、`src-tauri/src/space_analysis/file_removal.rs:92-98`、`src-tauri/src/space_analysis/file_removal.rs:163-177`、`src-tauri/src/space_analysis/file_removal.rs:206-229`（`normalized`, `is_protected_with`, `remove_one`, `remove_folder`）
- **问题现象与触发路径**：调用 `space_recycle_files` / `space_recycle_folders` 传入含 `..`（如 `C:\Users\me\..\Windows\foo`）、长路径前缀（`\\?\C:\Windows\foo`）或父目录为指向系统目录的符号链接/Junction 的路径时，`normalized` 仅做字符串替换，导致 `is_protected_with` 与 `folder_off_limits` 返回 `false` 并放行删除；此外 `remove_folder` 未检查 `walker::is_link_or_reparse_point`，对 OneDrive 云占位符等非符号链接重解析点的处理与 `low_space/remove.rs` 不一致。
- **根因分析**：在未折叠 `.`/`..`、未剥离 `\\?\`、未 `canonicalize()` 解析父目录符号链接的原始字符串上做前缀匹配。
- **修复建议**：
  1. 在 `normalized` 中剥离 `\\?\` 并折叠 `.`/`..` 路径组件（同时覆盖纯查询接口 `space_protected_paths`）。
  2. 在 `remove_one` / `remove_folder` 中先 `symlink_metadata` 并调用 `walker::is_link_or_reparse_point` 拒绝链接/重解析点，再对目标（或父目录）执行 `canonicalize()`，将剥离 `\\?\` 后的真实路径再次送入 `is_protected_with` / `folder_off_limits` 校验。
- **验收标准**：单测验证 `C:\Users\me\..\Windows\test.dll`、`\\?\C:\Windows\test.dll` 及经父目录 Junction 指向受保护目录的路径均被识别为 `protected` 并拒绝删除。

---

### [SEC-007] macOS 平台密钥保管库锁屏不自动锁定，且恢复密钥与保管库文件未设置 `0o600` 权限
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — Key Vault macOS 安全边界
- **维度 & 严重级别**：`security-review` / `code-review-and-quality` · **P1**
- **精确位置**：`src-tauri/src/vault/guard.rs:116-119`（`session_locked`）、`src-tauri/src/vault/session.rs:536-544`（`save_recovery`）、`src-tauri/src/vault/format.rs:155-199`（`write`, `stage`）
- **问题现象与触发路径**：macOS 用户锁屏后保管库不会自动锁库（仅依赖 10 分钟空闲超时或系统休眠）；导出的明文恢复密钥文件及保管库密文文件按默认 umask（通常 `0o644`）落盘，同机其他本地账户可读取恢复密钥明文。
- **根因分析**：`guard.rs` 非 Windows 分支硬编码返回 `false`；`save_recovery` 与 `format::write`/`stage` 在 Unix 平台未显式限制文件权限为 `0o600`。
- **修复建议**：在 macOS 上通过 CoreGraphics `CGSessionCopyCurrentDictionary()` 读取 `CGSSessionScreenIsLocked` 实现 `session_locked()`；在 `save_recovery` 与 `format::write`/`stage` 中使用 `OpenOptionsExt::mode(0o600)` 或 `std::fs::set_permissions` 显式设置 `0o600`（并在创建时即以 `0o600` 打开避免竞态窗口）。
- **验收标准**：macOS 锁屏 5 秒内收到 `vault-locked`（`reason = "session"`）；Unix 下 `save_recovery` 生成文件与保管库文件权限均为 `0o600`。

---

### [SEC-008] 提权空间分析助手令牌可预测，且提权 `DeepScan` 忽略取消信号导致 30 秒卡顿
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — 提权空间分析助手
- **维度 & 严重级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/space_analysis/elevated.rs:227-240`（`execute_request`）、`src-tauri/src/space_analysis/elevated.rs:383-397`（`request_token`）
- **问题现象与触发路径**：
  1. 用户启动管理员权限深度扫描后点击取消，父进程写入 `.cancel` 标记文件，但提权子进程中 `ElevatedOperation::DeepScan` 传入了永远不会被触发的 `CancellationToken::default()`，导致无法优雅中止，必须硬等 30 秒超时强杀。
  2. `request_token()` 仅拼接 `std::process::id()` 与系统时间戳纳秒值，未使用密码学安全随机数（CSPRNG），同机低权限进程可预测临时文件路径。
- **根因分析**：`DeepScan` 进度回调遗漏了 `if cancel_path.is_some_and(Path::exists) { token.cancel(); }`（`Cleanup` 分支第 221 行已实现）；令牌生成未复用 `getrandom`。
- **修复建议**：在 `DeepScan` 回调中轮询 `cancel_path` 并触发 `token.cancel()`；将 `request_token()` 改为使用 `getrandom` 生成 16 字节随机 hex。
- **验收标准**：单测验证传入已存在的 `cancel_path` 时 `DeepScan` 立即中止返回取消态；`request_token()` 输出 32 位不可预测 hex 字符串。

---

### [SEC-009] 运行期 Rust 依赖与构建期 npm 依赖存在多项已知高危 CVE
- **所属平台 / 模块**：跨端联动（Backend `src-tauri/Cargo.lock` + Frontend `package-lock.json`）
- **维度 & 严重级别**：`security-review` · **P1**
- **精确位置**：`src-tauri/Cargo.lock`、`src-tauri/Cargo.toml`、`package.json`、`package-lock.json`
- **问题现象与触发路径**：
  - `cargo audit --file src-tauri/Cargo.lock --no-fetch` 检出 **25 项安全漏洞**，其中直接处于运行期网络/存储/加密路径的关键组件包括：
    - `rustls 0.23.40`（`RUSTSEC-2026-0285`, `0346`, `0348`, `0349`）、`rustls-webpki 0.103.13`（`RUSTSEC-2026-0382`：证书校验可能接受不受信任的中间证书）、`webpki-roots 1.0.8`（`RUSTSEC-2026-0381`）——被 `ureq` 用于更新下载、AI API 与 Git API。
    - `libsqlite3-sys 0.36.0`（`RUSTSEC-2026-0459`：C SQLite 漏洞）——用于 `webchat` 与 `sessions` SQLite 存储。
    - `curve25519-dalek 4.1.3`（`RUSTSEC-2026-0620`：AVX-512 标量乘法算术缺陷）——用于签名与 SSH 密钥。
    - `zip 2.4.2`（6 项：`RUSTSEC-2026-0367/0368/0369/0429/0545/0548`）。
    - `url 2.5.8`（`RUSTSEC-2026-0592`）、`quick-xml 0.39.4`（`RUSTSEC-2026-0194/0195`）、`zstd 0.13.3` / `zstd-safe 7.2.4`（4 项）。
  - `npm audit --registry=https://registry.npmjs.org` 检出 **28 项漏洞**（3 critical: `vitest`/`tinypool`/`cross-spawn`; 6 high: `vite`/`tar`/`undici`/`brace-expansion`/`source-map-js`/`zod`; 19 moderate），主要位于开发/构建/测试工具链。
- **根因分析**：`Cargo.lock` 与 `package-lock.json` 长期未同步上游安全补丁版本。
- **修复建议**：单独提交依赖安全升级 PR：先执行 `cargo update` 将 `rustls`、`rustls-webpki`、`webpki-roots`、`libsqlite3-sys`、`curve25519-dalek`、`zip`、`url`、`quick-xml`、`zstd` 升至已修复版本；再升级 `package-lock.json` 中的 `vite`/`vitest` 及受影响传递依赖。
- **验收标准**：重新运行 `cargo audit --file src-tauri/Cargo.lock --no-fetch` 与 `npm audit --registry=https://registry.npmjs.org`，运行期高危/严重漏洞清零，且全套前后端测试与打包通过。

---

### [BUG-001] macOS `ask_login_shell` 先等子进程退出再读 `stdout`，大输出时发生管道死锁
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — macOS Shell 环境继承与代理探测
- **维度 & 严重级别**：`find-bugs` · **P1**
- **精确位置**：`src-tauri/src/macos/shell_env.rs:34-65`（`ask_login_shell`）
- **问题现象与触发路径**：macOS 用户的 `.zshrc`/`.zprofile` 若在启动时输出超过系统管道缓冲区（16–64 KB）的日志或提示，主线程在 `try_wait()` 轮询循环中从未读取 `stdout`，导致子进程写满管道后永久阻塞直至 4 秒超时被强杀，进而引发 `PATH` 继承失败（所有 CLI 误报未安装）或代理探测失效。
- **根因分析**：配置了 `Stdio::piped()` 却未在等待退出前并发排空子进程标准输出。
- **修复建议**：`spawn()` 后立即 `child.stdout.take()` 交由独立线程执行 `read_to_string`，主线程按超时轮询 `try_wait()`；正常退出后 `join` 读取线程取结果，超时则先 `kill()` + `wait()` 再 `join` 读取线程防止线程泄漏。
- **验收标准**：新增单测模拟子进程输出 128 KB 数据加 `MARK`，验证在远小于超时时间内成功返回完整内容且无死锁。

---

### [BUG-002] `Vault::confirm_recovery` 过早 `.take()` 消费待确认凭据，写盘失败后无法重试
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — Key Vault 会话状态机
- **维度 & 严重级别**：`find-bugs` / `sharp-edges` · **P1**
- **精确位置**：`src-tauri/src/vault/session.rs:571-619`（`confirm_recovery`）
- **问题现象与触发路径**：用户新建保管库或重置恢复密钥，在最后一步点击确认时，若写盘阶段遭遇瞬时 IO 错误（如杀毒软件占用、磁盘瞬时只读），因第 577 行已调用 `inner.pending.take()` 消费待确认状态，用户再次点击确认将直接报错 `E_VAULT_NO_PENDING`，被迫放弃刚刚保存的恢复密钥重头再来。
- **根因分析**：在可失败的加密写盘操作完成之前，提前对内存状态机执行了破坏性 `.take()`。
- **修复建议**：先通过 `inner.pending.as_ref()` 借用待确认凭据完成加密与 `write_body_rekeyed`，全部写盘成功后最后再执行 `inner.pending = None`。
- **验收标准**：新增单测模拟首次写盘失败后 `status().pending` 仍为 `true`，解除故障后再次调用 `confirm_recovery` 成功完成初始化/重置。

---

### [CONFLICT-001] 磁盘清理前端 Store 存在双击并发启动、监听器泄漏与多扫描竞态覆盖
- **所属平台 / 模块**：Desktop Frontend (`src/`) — 磁盘空间分析清理 Store
- **维度 & 严重级别**：`find-bugs` / `sharp-edges` · **P1**
- **精确位置**：`src/features/space-analysis/cleanupStore.ts:74-160`（`loadCleanupCandidates`, `toggleCleanupNode`, `prepareCleanupPlan`, `startCleanup`）
- **问题现象与触发路径**：
  1. 用户快速双击「开始清理」：在首个 `space_cleanup_start` 返回前第二次点击并发触发第二条清理任务，且首次注册的 `listen` 卸载句柄被覆盖导致事件监听器泄漏。
  2. 清理处于 `queued` 或 `cancelling` 状态时：`toggleCleanupNode` 仅判断 `state === "running"`，允许用户修改勾选并将 `plan` 置 `null`，导致正在进行的清理任务后续进度事件被全部丢弃。
  3. 用户快速切换不同扫描任务：连续调用 `loadCleanupCandidates` / `prepareCleanupPlan` 时，先发后至的旧响应覆盖当前最新状态。
- **根因分析**：缺少启动互斥锁、单例监听器初始化 Promise、完整非终态忙态判断（`!terminal(state)`）以及递增请求代际号（generation counter）。
- **修复建议**：
  1. 引入 `starting` 互斥标记与单例 `listenPromise` 防止并发启动与重复订阅。
  2. 统一忙态判断为 `!terminal(progress.state)`（覆盖 `queued`、`running`、`cancelling`）。
  3. 引入递增 `requestGen`，在 `await` 返回后比对代际号丢弃过期响应。
- **验收标准**：在 `cleanupStore.test.ts` 补齐并发 `startCleanup`、`queued` 态调用 `toggleCleanupNode` 与乱序返回的 `loadCleanupCandidates` 三个回归测试并全部通过。

---

### [CONFLICT-002] 浏览器扩展登录捕获在点击任意非提交按钮时误触发保存弹窗
- **所属平台 / 模块**：Browser Extension (`extension/`) — 网站登录捕获
- **维度 & 严重级别**：`find-bugs` / `sharp-edges` · **P1**
- **精确位置**：`extension/src/logins/content.ts:124-129`（`watchSubmits`）
- **问题现象与触发路径**：用户在登录页输入密码后，点击「显示/隐藏密码」眼睛图标、清空输入框按钮或「忘记密码」按钮，立即弹出「保存到 Stacker 密钥保管？」悬浮条，误捕获尚未提交或输错的密码。
- **根因分析**：全局 `click` 监听无差别匹配所有 `button, input[type=submit], [role=button]`，未排除辅助型非提交按钮。
- **修复建议**：排除显式 `type="reset"`、带 `aria-pressed` / `aria-expanded` 或匹配显隐密码/清空/关闭语义的辅助按钮；当密码框位于 `<form>` 内时优先依赖 `submit` 事件与密码框 `Enter` 键，仅对无原生提交的 SPA 按钮做兜底匹配。
- **验收标准**：在 `extension/src/logins/logins.test.ts` 新增单测：点击 `<button type="button" aria-label="Show password">` 不触发 `logins-captured`，而点击 `<button type="submit">` 与按 `Enter` 正常触发。

---

### [BUG-003] 扩展批量删除弹窗 `start()` 缺少异常处理，前置失败时界面永久卡在转圈态
- **所属平台 / 模块**：Browser Extension (`extension/`) — 管理页删除对话框
- **维度 & 严重级别**：`find-bugs` · **P1**
- **精确位置**：`extension/src/ui/manage/DeleteDialog.tsx:53-61`（`start`）
- **问题现象与触发路径**：批量删除对话时若 `onRun` 在逐项回写前抛出异常（如 IndexedDB/Bridge 断连），`finally` 将 `running` 置为 `false`，但所有条目的 `results` 状态仍停留在 `pending`（界面每行持续显示旋转 `<LoadingOutlined />`）并产生未捕获 Promise 拒绝。
- **根因分析**：`try ... finally` 缺少 `catch` 分支收敛异常并更新残留 `pending` 条目状态。
- **修复建议**：补充 `catch (err)` 分支，将所有仍处于 `pending` 的条目更新为 `failed` 并附带可读错误原因。
- **验收标准**：在 `DeleteDialog.test.tsx` 模拟 `onRun` reject，验证无未捕获异常、界面无残留转圈图标且展示错误提示。

---

### P2（中等）

---

### [SEC-010] macOS 自动更新暂存目录拼接未清洗的 `version` 参数
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — macOS 自动更新器
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P2**
- **精确位置**：`src-tauri/src/update.rs:487-494`、`src-tauri/src/update.rs:556`、`src-tauri/src/macos/updater.rs:84-91`（`stage_beside`）
- **问题现象与触发路径**：`update.rs:556` 将未经清洗的原始 `version` 字符串传入 `stage_beside`，而 `stage_beside` 在执行 `codesign` 与 `Info.plist` 校验之前就先执行 `remove_dir_all(parent.join(format!("{STAGE_PREFIX}{version}")))`；若更新元数据中的 `version` 含 `/` 或 `..`，可能在签名校验前误删父目录之外的路径。
- **根因分析**：版本号字符清洗仅作用于临时 zip 文件名，未传递到 `stage_beside`，且 `stage_beside` 入口缺少防卫性校验。
- **修复建议**：在 `stage_beside` 入口强校验 `version` 非空、仅含 `[A-Za-z0-9.-]` 且不含 `..`，并在 `update.rs` 统一传入清洗后的版本号。
- **验收标准**：单测验证传入 `"../other"` 或 `"1.0/../../x"` 时 `stage_beside` 直接返回 `Err` 且不调用 `remove_dir_all`。

---

### [SEC-011] 生产 CSP 残留开发服务器白名单，且前端日志脱敏遗漏 `sk-` 系列 AI 密钥
- **所属平台 / 模块**：跨端联动（Desktop Backend `src-tauri/` + Desktop Frontend `src/`）
- **维度 & 严重级别**：`security-review` / `sharp-edges` · **P2**
- **精确位置**：`src-tauri/tauri.conf.json:28`、`src-tauri/tauri.bundle.conf.json:1-7`、`src/invoke.ts:6-14`（`safeLogText`）、`src-tauri/src/ai_config.rs:297-300`
- **问题现象与触发路径**：
  1. 生产安装包继承 `tauri.conf.json` 的 CSP，`connect-src` 仍放行 `http://localhost:5173` 与 `ws://localhost:5173`，扩大本地端口探测/通信暴露面。
  2. 当外部 LLM API 400/401 报错响应体回显部分 `sk-` / `sk-ant-` 密钥时，`safeLogText` 未对其进行脱敏，可能写入前端日志。
- **根因分析**：`tauri.bundle.conf.json` 未覆写生产环境 `app.security.csp`；`safeLogText` 正则未覆盖主流 `sk-` 前缀密钥格式。
- **修复建议**：在 `tauri.bundle.conf.json` 覆写 `app.security.csp` 移除 `localhost:5173`；在 `safeLogText` 中补充 `/\bsk-(?:ant-)?[A-Za-z0-9_-]{16,}\b/g` 替换为 `[REDACTED]`。
- **验收标准**：核验 `tauri.bundle.conf.json` 不含 `localhost:5173`；在 `invoke.test.ts` 新增单测验证 `sk-proj-...` 与 `sk-ant-...` 均被脱敏为 `[REDACTED]`。

---

### [BUG-004] 同条目内多个保密字段名规范化冲突时在凭据管理器中静默覆盖
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — Key Vault 凭据镜像
- **维度 & 严重级别**：`find-bugs` · **P2**
- **精确位置**：`src-tauri/src/vault/wincred.rs:90-121`（`named`）
- **问题现象与触发路径**：同一保管库条目包含 3 个清洗后同名的保密字段（如 `API:Key`、`API?Key`、`API/Key`）时，第 2 个和第 3 个字段都会拼接相同的 `#{entry.id[..6]}` 后缀，导致第 3 个字段在 Windows 凭据管理器 / macOS 钥匙串中静默覆盖第 2 个字段。
- **根因分析**：去重逻辑仅考虑了不同条目之间的同名冲突，未对同一条目内多次冲突追加递增序号。
- **修复建议**：首轮冲突拼 `#{short}`，若在 `taken` 集合中仍冲突则循环追加 `#{short}-{n}`（`n = 2, 3, ...`）直至 `taken.insert(...)` 返回 `true`。
- **验收标准**：在 `wincred.rs` 新增单测验证同条目 3 个清洗后同名保密字段生成 3 个互不重复的 target 名。

---

### [BUG-005] 扩展 MV3 Service Worker 内存态同步定时器易丢失 & 管理页异步正文搜索存在竞态
- **所属平台 / 模块**：Browser Extension (`extension/`)
- **维度 & 严重级别**：`find-bugs` / `sharp-edges` · **P2**
- **精确位置**：`extension/src/background.ts:69-99`（`flushTimer`, `lastSyncAt`）、`extension/src/ui/manage/App.tsx:79-86`、`extension/src/ui/manage/App.tsx:96-99`（`guarded`）
- **问题现象与触发路径**：
  1. MV3 Service Worker 空闲 30 秒被浏览器回收后，内存变量 `lastSyncAt` 归零且未触发的 `flushTimer` 丢失，导致待同步 outbox 延迟或丢失及时补发。
  2. 管理页开启「搜正文」期间刷新列表，旧异步读取请求缺少取消标志，后返回时会用旧数据覆盖新 `bodies`；同时 `guarded` 辅助函数未阻止并发重入。
- **根因分析**：Service Worker 依赖进程内易失状态与 `setTimeout`；React `useEffect` 未清理过期异步任务。
- **修复建议**：将 `lastSyncAt` 持久化到 `chrome.storage.session` 并通过 `chrome.alarms` 兜底补发 outbox；在 `App.tsx` 的 `inBody` effect 中引入 `let alive = true` 清理标志，并为 `guarded` 增加 ref 互斥锁。
- **验收标准**：快速切换「搜正文」与刷新列表不发生旧正文覆盖；Service Worker 休眠重启后能恢复 `lastSyncAt` 并在 alarm 触发时补发 outbox。

---

### [UX-001] 跨平台文案不一致：macOS 界面多处硬编码“Windows 凭据管理器”
- **所属平台 / 模块**：跨端联动（Desktop Frontend + Browser Extension）
- **维度 & 严重级别**：`ux-heuristics`（尼尔森 #2 系统与现实匹配、#4 一致性与标准）· **P2**
- **精确位置**：`src/features/vault/VaultWorkspace.tsx:111-115`、`src/features/vault/EntryList.tsx:165`、`src/features/vault/EntryList.tsx:187`、`extension/src/logins/content.ts:65`
- **问题现象与触发路径**：在 macOS 环境下，保管库筛选下拉框、分组行凭据图标 tooltip（第 187 行已按 `IS_MAC` 将图标切换为 `ti-key`，却仍提示“其中有条目放进了 Windows 凭据管理器”）、单条目的“给 AI”按钮 tooltip 以及浏览器扩展的保存登录悬浮条，均硬编码出现「Windows 凭据管理器」。
- **根因分析**：文案未统一按 `IS_MAC` / 运行平台区分。
- **修复建议**：桌面端 3 处统一根据 `IS_MAC` 切换为「系统钥匙串」与「Windows 凭据管理器」；扩展端改为中性的「系统凭据库」或按平台区分。
- **验收标准**：核查上述 4 处在 macOS 下不再出现“Windows 凭据”字样，且 `npm run check:i18n` 通过。

---

### [UX-002] 键盘无障碍阻断、Hover 隐藏操作与破坏性操作/表单丢弃缺少防呆
- **所属平台 / 模块**：跨端联动（Desktop Frontend + Browser Extension）
- **维度 & 严重级别**：`web-design-guidelines` / `ux-heuristics`（尼尔森 #3 用户控制与自由、#5 防错）· **P2**
- **精确位置**：
  - `src/pages/Java.tsx:380-383`、`src/pages/Node.tsx:457-460`、`src/VersionManager.tsx:527-530`（作用域切换 `<div className="opt" onClick>`）
  - `src/features/vault/EntryList.tsx:180`（外层分组行 `<div onClick>` 非语义化；注：第 194 行已有展开 `<button>`，键盘非完全阻断）
  - `src/features/vault/EntryEditor.tsx:156`（关闭表单直接丢弃未保存修改）
  - `extension/src/ui/style.css:34-35`（`.folder-row .tools` 仅 `:hover` 显示，缺 `:focus-within`）
  - `extension/src/ui/manage/App.tsx:300`、`extension/src/ui/popup/Popup.tsx:55-59`（纯图标按钮缺 `aria-label`）
  - `extension/src/ui/popup/Popup.tsx:93`（摘录删除无二次确认或撤销）
- **问题现象与触发路径**：
  1. 键盘用户使用 `Tab` 键完全无法聚焦或切换 Java/Node/通用版本管理页面的「当前用户 / 系统全局」作用域选项。
  2. 在 Vault 编辑器修改多个保密字段后误触关闭按钮或 `Esc`，改动直接静默丢失。
  3. 扩展管理页文件夹操作按钮仅在鼠标悬停时可见，键盘聚焦无法呼出；Popup 中点击摘录删除图标即刻不可逆删除。
- **根因分析**：使用不可聚焦的 `<div>` 承载交互逻辑、CSS 隐藏工具栏未考虑 `:focus-within`、缺少表单脏状态检查与破坏性操作防呆。
- **修复建议**：作用域单选项改用 `<button type="button" role="radio" aria-checked={...}>`；补充 `.folder-row:focus-within .tools { display: flex; }`；补齐纯图标按钮 `aria-label`；`EntryEditor` 维护 `dirty` 状态并在关闭前二次确认；Popup 摘录删除增加 `Popconfirm` 或撤销 Toast。
- **验收标准**：仅用键盘 `Tab`/`Enter`/`Space` 可完整操作作用域切换与扩展文件夹工具栏；关闭已编辑表单与删除摘录均有防呆保护。

---

### [UX-003] 扩展登录自动填充下拉框存在 `focusout` 150ms 竞态导致慢点击失效
- **所属平台 / 模块**：Browser Extension (`extension/`) — 网站登录填充
- **维度 & 严重级别**：`ux-heuristics` / `sharp-edges` · **P2**
- **精确位置**：`extension/src/logins/content.ts:74-106`（`attachFill`）
- **问题现象与触发路径**：用户点击自动填充下拉框中的账号按钮时，`mousedown` 会先触发原 `<input>` 的 `focusout`，启动 `setTimeout(hide, 150)`；若用户按住鼠标超过 150ms 才松开（或触控板轻按稍慢），下拉框在 `click` 触发前已被移除，填充静默失败。
- **根因分析**：下拉菜单容器/按钮未在 `mousedown` 阶段调用 `event.preventDefault()` 阻止输入框失焦。
- **修复建议**：在下拉列表容器 `list`（或每个 `item`）上监听 `mousedown` 并调用 `event.preventDefault()`，待 `click` 完成账号密码填充后再显式调用 `hide()`。
- **验收标准**：在 `logins.test.ts` 或浏览器实测中，按下鼠标等待 300ms 后松开点击账号项仍能稳定完成填充。

---

### [QUAL-001] Win32 DPAPI 封装重复且行为不一致，且存在 23 个超千行巨型文件
- **所属平台 / 模块**：跨端联动（Desktop Backend `src-tauri/` + Desktop Frontend `src/`）
- **维度 & 严重级别**：`code-review-and-quality` · **P2**
- **精确位置**：`src-tauri/src/dpapi.rs:4-78` vs `src-tauri/src/ai_config.rs:321-378`；超千行热点文件包括 `src-tauri/src/git.rs`（3368 行）、`src-tauri/src/pyenv.rs`（2750 行）、`src/i18n.ts`（2738 行）、`src-tauri/src/vault/session.rs`（2259 行）等
- **问题现象与触发路径**：仓库内同时维护两套 Win32 DPAPI 封装：`dpapi.rs` 基于旧 crate `winapi`，未传 `CRYPTPROTECT_UI_FORBIDDEN` 且未 zeroize 明文缓冲；`ai_config.rs` 又基于 `windows-sys` 重写了一套带 `CRYPTPROTECT_UI_FORBIDDEN` 的实现，增加安全修复遗漏风险。同时大量超千行单文件增加了后续修改引入回归的概率。
- **根因分析**：功能迭代过程中未复用公共底层加密原语，且缺少单文件职责拆分规范。
- **修复建议**：将 `src-tauri/src/dpapi.rs` 统一升级为 `windows-sys` + `CRYPTPROTECT_UI_FORBIDDEN` + `Zeroize`，移除 `ai_config.rs` 中的重复实现；后续修改超千行文件时按子域（如模型、命令、系统适配）渐进拆分。
- **验收标准**：全仓库仅保留单一 `dpapi` 模块供 `vault` 与 `ai_config` 共用，`cargo clippy --all-targets -- -D warnings` 与 `cargo test` 全绿。

---

### P3（建议）

---

### [QUAL-002] macOS `keychain::quoted` 未拒绝换行符，内部 API 存在 `security -i` 命令注入隐患
- **所属平台 / 模块**：Desktop Backend (`src-tauri/`) — macOS Keychain 封装
- **维度 & 严重级别**：`sharp-edges` / `code-review-and-quality` · **P3**
- **精确位置**：`src-tauri/src/macos/keychain.rs:20-22`、`src-tauri/src/macos/keychain.rs:58-69`（`quoted`, `add`）
- **问题现象与触发路径**：`keychain::add` 通过向 `security -i` 管道写入命令行来写入钥匙串项，`quoted` 仅转义 `\` 与 `"` 而未拒绝 `\n`/`\r`。尽管当前调用方传入的 `service` 均经过清洗或为常量、暂不可直接利用，但一旦未来新调用方传入含换行的字符串即会导致 `security -i` 执行额外指令。
- **根因分析**：底层内部 API 依赖调用方自律，未做到“安全默认 / 防误用”。
- **修复建议**：在 `keychain::add` 入口校验 `if service.chars().any(char::is_control) { return Err(...); }`。
- **验收标准**：新增单测验证 `service` 含 `\n` 或 `\r` 时 `write` / `create` 返回 `Err`。

---

### [UX-004] `VaultWorkspace` 筛选表单缺少无障碍标签 & 弹窗容器 `outline: none` 缺焦点替代
- **所属平台 / 模块**：Desktop Frontend (`src/`) — Key Vault 工作区与全局弹窗样式
- **维度 & 严重级别**：`web-design-guidelines` · **P3**
- **精确位置**：`src/features/vault/VaultWorkspace.tsx:97-115`、`src/styles.css:451`
- **问题现象与触发路径**：屏幕阅读器用户在 Vault 工具栏聚焦搜索框和两个筛选 `<select>` 时无法获知控件用途；弹窗容器设置 `outline: none` 且未提供替代焦点样式，键盘聚焦弹窗时缺少视觉指示。
- **根因分析**：未给工具栏表单控件绑定 `<label>` 或 `aria-label`，全局弹窗样式直接移除了焦点轮廓。
- **修复建议**：为工具栏搜索 `<input>` 和两个 `<select>` 补充 `aria-label`；在 `src/styles.css` 中为弹窗容器补充 `:focus-visible` 焦点边框样式。
- **验收标准**：无障碍检查无 Missing Label 告警，键盘聚焦弹窗时可见清晰焦点环。

---

## 3. 推荐修复批次路线图

| 批次 | 目标 | 包含问题编号 | 关联关系与合并修复建议 |
|---|---|---|---|
| **第 1 批（P0 止血）** | 堵住本地提权与任意文件写入高危漏洞 | `SEC-001`, `SEC-002` | ① `SEC-001`（`winadmin.rs`）可与 `SEC-008`（`elevated.rs`）合并设计统一的提权请求文件校验与 CSPRNG 令牌规范；<br>② `SEC-002`（`sessions/transfer.rs`）独立快速止血并补齐恶意 zip 回归测试。 |
| **第 2 批（P1 缺陷与冲突）** | 修复命令注入、依赖 CVE、死锁与并发竞态 | `SEC-003`, `SEC-004`, `SEC-005`, `SEC-006`, `SEC-007`, `SEC-008`, `SEC-009`, `BUG-001`, `BUG-002`, `BUG-003`, `CONFLICT-001`, `CONFLICT-002` | ① **扩展登录链路合并**：`SEC-004` + `CONFLICT-002`（可顺带合并 `UX-003`）统一在登录填充/捕获模块联调；<br>② **Key Vault 安全与状态机合并**：`SEC-005` + `SEC-007` + `BUG-002` 同属 Vault 模块，建议同批验证；<br>③ **磁盘空间分析合并**：`SEC-006` + `SEC-008` + `CONFLICT-001` 合并回归；<br>④ **依赖升级独立 PR**：`SEC-009` 单独提交 PR，隔离升级回归面；<br>⑤ `SEC-003`、`BUG-001`、`BUG-003` 各自独立修复。 |
| **第 3 批（P2 体验与质量）** | 消除边界隐患、跨端不一致与无障碍阻断 | `SEC-010`, `SEC-011`, `BUG-004`, `BUG-005`, `UX-001`, `UX-002`, `UX-003`, `QUAL-001` | ① **跨端 UX & a11y 专项**：`UX-001` + `UX-002` + `UX-003` 合并修复并统一跑 `check:i18n` 与键盘走查；<br>② **安全基线与底层收敛**：`SEC-011` + `QUAL-001` 合并收口；<br>③ `SEC-010`、`BUG-004`、`BUG-005` 按模块独立修复。 |
| **第 4 批（P3 优化）** | 内部 API 防呆与细节打磨 | `QUAL-002`, `UX-004` | 随常规迭代顺手清理，可分别附带在 macOS 与 Vault UI 改动中。 |

---

## 4. 审计范围边界说明（供后续专项参考）

1. **macOS 专属代码未实机编译运行**：当前工作区位于 Windows 环境，`src-tauri/src/macos/*` 的审查基于静态代码走查，修复后需在 macOS 实机补跑 `cargo test`。
2. **上游安装脚本信任模型**：`src-tauri/src/agents/install/vendor.rs` 调用官方远程脚本（如 `irm https://claude.ai/install.ps1 | iex`）属于上游厂商官方安装方式，但缺乏哈希/签名校验；是否改为下载校验或二次确认属于产品策略权衡，未列入缺陷。
3. **其余超大型模块**：`src-tauri/src/pyenv.rs`、`src-tauri/src/sources.rs`、`src-tauri/src/space_analysis/compress.rs`（含 `ffmpeg` 外部调用）及 `extension/src/sites/*.ts` 已完成高危模式扫描，若后续继续深挖可优先审查 `compress.rs` 参数校验与站点适配器分页/重试边界。

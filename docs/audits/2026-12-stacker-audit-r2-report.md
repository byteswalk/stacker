# Stacker (`envswitch`) 第二轮深度审计报告（代码质量 / 缺陷 / 漏洞 / 性能）

> **审计基准**：`HEAD = e2a203ea980e433b7e0f71790d30a044f728ceef`（严格只读审计，未修改任何业务源码或配置文件）  
> **应用方法论**：`code-review-and-quality`、`find-bugs`、`sharp-edges`、`security-review` + 性能热点专项分析  
> **前序残余核验**：第一轮复核指出的 `SEC-003`（`installer.rs` `cmd /c start ""`）确认已修复无回归；最新 `HEAD` 下 `cargo audit --no-fetch` 与 `npm audit` 均为 **0 漏洞**。

---

## 1. 审计总览

本轮重点深挖了第一轮未逐行精读的大型业务模块与近期新增/改动代码（`backup.rs`、`pyenv.rs`、`custom.rs`、`sources.rs`、`git.rs`、`space_analysis/compress.rs`、`space_analysis/protection.rs`、`space_analysis/low_space/*`、`sessions/footprint/*`、`sessions/leftovers/*`、`sessions/rollout.rs`、`src/features/sessions/SpacePanel.tsx`、`extension/src/sites/*`），共检出 **19 项已核验高置信度问题**：

| 严重级别 | 数量 | 问题编号与核心摘要 |
|---|---:|---|
| **P0** | 0 | 无直接无认证远程 RCE |
| **P1** | 8 | `SEC-101` pyenv 命令注入；`SEC-102` `compress.rs` 绕过保护名单与链接防护；`SEC-103` FFmpeg 协议白名单缺失；`SEC-104` Maven XML / Gradle Groovy 注入；`SEC-105` 保护名单未 `canonicalize` + 并发写竞态；`SEC-106` `backup::restore` 任意文件覆写及注册表/环境变量写入；`SEC-107` `pyenv_uninstall_version` `".."`/`"."` 路径穿越删除；`BUG-101` `git.rs` 管道死锁 + macOS 超时永挂 |
| **P2** | 10 | `SEC-108` `custom.rs` 换行注入、`import_merge` 零校验、明文凭据无脱敏备份；`SEC-109` `footprint_execute` 绕过保护名单 + 非原子 `E_BUSY`；`BUG-102` `low_space` 取消竞态；`BUG-103` `compress.rs` 并发冲突与误杀 `detect_tools`；`BUG-104` 扩展空页死循环与 ChatGPT 过期 Token 永不刷新；`BUG-105` `SpacePanel.tsx` 扫描与 `askAi` 双竞态 + 渲染热点；`BUG-106` `backup.rs` `read_preview` UTF-8 截断 Panic；`BUG-107` `custom.rs` `pip_ini` 漏编码 + Maven/Gradle `apply_auth` 覆写代理与 `localRepository`；`SHARP-101` Maven 换源丢弃 `<servers>`/`<profiles>`；`PERF-101` 会话扫描冗余 `stat` + 测图全量解码 + `rollout.rs` `.zst` 无上限 |
| **P3** | 1 | `QUAL-101` `grok.ts` $O(N^2)$ 去重、`speedtest_hosts` 无并发上限、核心文件持续超千行 |
| **合计** | **19** | `SEC` 9 项 · `BUG` 7 项 · `SHARP` 1 项 · `PERF` 1 项 · `QUAL` 1 项 |

---

## 2. P1 问题明细（优先修复）

### [SEC-106] `backup::restore` 未校验备份路径与来源，构成任意文件覆写及任意注册表/环境变量写入
- **所属模块**：Desktop Backend (`src-tauri/`) — 配置备份与还原
- **维度 & 级别**：`security-review` · **P1**
- **精确位置**：`src-tauri/src/backup.rs:574-588`（`restore`）、`src-tauri/src/sources.rs:1885-1887`（`restore_backup`）、`src-tauri/src/lib.rs:362`
- **问题现象与根因**：同文件的 `backup_detail`（L371）与 `delete_backup`（L500）均调用 `ensure_backup_path` 限制在 `backup_root()` 内且校验 `.bak`，但暴露给前端的 `restore_backup(path, origin)` → `backup::restore` 完全未调用 `ensure_backup_path`，也未核验 `origin` 是否与 `.origin.json` 一致，直接 `create_dir_all` + `fs::copy(backup_path, origin)` 或转发至 `restore_registry`/`restore_env`。
- **修复建议**：
  1. 在 `backup::restore` 入口强制调用 `let p = ensure_backup_path(backup_path)?;`；
  2. 强制从 `p.parent().and_then(read_origin)` 读取真实 `origin`（忽略或强校验外部传入的 `origin`，缺失 `.origin.json` 则拒绝）；
  3. 文件还原目标增加 `is_protected_with` 校验并拒绝符号链接。
- **验收标准**：单测验证传入 `backup_root()` 外路径或篡改 `origin` 均返回 `Err` 且目标文件无变化。

---

### [SEC-107] `pyenv_uninstall_version` 允许 `".."` / `"."` 路径穿越，可删除整个 `pyenv-win` 目录
- **所属模块**：Desktop Backend (`src-tauri/`) — Python 版本管理
- **维度 & 级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/pyenv.rs:2303-2331`（`pyenv_uninstall_version`）
- **问题现象与根因**：第 2305–2311 行允许字符 `.`，`".."` 与 `"."` 均通过校验；Rust 的 `versions_dir.join("..")` 是纯词法拼接，`starts_with(&versions_dir)` 依然返回 `true`，随后 `fs::remove_dir_all(&target)` 会删除整个 `pyenv-win` 根目录或全部版本。
- **修复建议**：提取公共 `validate_pyenv_version`（拒绝 `.`、`..` 及包含 `..`），并在 `remove_dir_all` 前对 `target` 与 `versions_dir` 执行 `canonicalize()` 校验 `real_target.parent() == Some(real_versions_dir.as_path())`。
- **验收标准**：单测验证 `".."`、`"."`、`"3.12..1"` 均返回 `Err` 且不触碰文件系统。

---

### [SEC-101] `pyenv_set_global` 存在 Windows `cmd /c` 命令注入
- **所属模块**：Desktop Backend (`src-tauri/`) — Python 版本管理
- **维度 & 级别**：`security-review` · **P1**
- **精确位置**：`src-tauri/src/pyenv.rs:38-59`（`run_pyenv_bat`）、`src-tauri/src/pyenv.rs:409-416`（`pyenv_set_global`）
- **问题现象与根因**：`pyenv_set_global(version)` 未校验 `version`，直接拼入 `Command::new("cmd").args(&["/c", bat, "global", &version])`；不含空格的参数在 Windows 上不加引号，`3.12.10&calc.exe` 会被 `cmd.exe` 执行。
- **修复建议**：在 `pyenv_set_global` 入口调用 `validate_pyenv_version(&version)`；并在 `run_pyenv_bat` 对所有 `args` 拒绝 `cmd.exe` 元字符（`&|<>^%!"\r\n`）。
- **验收标准**：单测验证 `"3.12.10&whoami"`、`"3.12|dir"` 在两层均被拒绝。

---

### [SEC-102] `space_analysis/compress.rs` 绕过用户保护名单且缺失符号链接 / Junction 系统目录校验
- **所属模块**：Desktop Backend (`src-tauri/`) — 媒体/文档无损与有损压缩
- **维度 & 级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/space_analysis/compress.rs:986-996`（`check`）、`L1096-L1228`（`run_one`）、`L1256-L1298`（`space_compress_run`）
- **问题现象与根因**：未调用 `protection::current()`，保护名单内文件仍会被重编码+回收或 `compact.exe` 压缩；`check()` 仅对原始路径做 `is_protected_with` 与跟随链接的 `fs::metadata`，未用 `symlink_metadata` 拒绝重解析点，也未 `canonicalize` 二次校验系统目录。
- **修复建议**：`space_compress_run` 开头 fail-closed 加载 `protection::current()?`；`check()` 增加 `protection.is_protected(&path)`、`symlink_metadata` 重解析点拒绝与 `canonicalize` 后二次系统目录校验。
- **验收标准**：单测验证保护名单文件、指向系统目录的 Junction 下文件、保护名单损坏时均被拒绝且原文件无改动。

---

### [SEC-103] `compress.rs` 调用 `ffprobe`/`ffmpeg` 未限制协议白名单（本地伪媒体触发 SSRF / 任意文件读取）
- **所属模块**：Desktop Backend (`src-tauri/`) — 媒体压缩
- **维度 & 级别**：`security-review` · **P1**
- **精确位置**：`src-tauri/src/space_analysis/compress.rs:517-533`（`probe`）、`L831-L859`（`encode`）
- **问题现象与根因**：未传 `-protocol_whitelist file`，且 `ffprobe` 直接传位置参数无 `-i`；伪装成 `.mp4`/`.ts` 的 HLS/M3U8 或 concat 文本可诱导 FFmpeg 发起外部 HTTP(S) 请求或读取任意本地文件。
- **修复建议**：在 `ffprobe` 与 `ffmpeg` 输入前固定加入 `["-protocol_whitelist", "file"]`，`ffprobe` 使用 `-i <path>`。
- **验收标准**：构造含 `#EXTM3U` + `http://127.0.0.1:<port>/x` 的伪 `.mp4` 调用 `probe`/`encode`，确认本地端口无请求且返回错误。

---

### [SEC-104] `sources.rs` Maven `settings.xml` 无 XML 转义、Gradle `init.gradle` 未拦截换行与非法 `proxy_host`
- **所属模块**：Desktop Backend (`src-tauri/`) — 镜像源配置生成
- **维度 & 级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/sources.rs:1019-1043`（`maven_settings_template`）、`L1090-L1116`（`groovy_single_escape`, `gradle_init_template`）、`L1137-L1154`（`parse_proxy`）
- **问题现象与根因**：`maven_settings_template` 直接插值 `mirror.name`/`url`/`proxy.host`/`non`/`local_repository` 无 XML 转义；`groovy_single_escape` 未处理 `\r`/`\n` 且 `parse_proxy` 未校验 `proxy_host`，可向 `init.gradle` 注入 Groovy 代码。
- **修复建议**：增加 `xml_escape` 覆盖全部 XML 插值；`parse_proxy` 校验 `host` 仅含 `[A-Za-z0-9._:-]`；`groovy_single_escape` 拒绝或转义 `\r`/`\n`。
- **验收标准**：单测验证 `mirror.name = "R&D <test>"` 生成合法 XML；含换行/引号的 `proxy_host` 被拒绝或安全转义。

---

### [SEC-105] `protection.rs` 规则未 `canonicalize` 导致路径别名绕过，且增删规则无锁并发写固定 `.tmp` 文件
- **所属模块**：Desktop Backend (`src-tauri/`) — 磁盘清理保护名单
- **维度 & 级别**：`security-review` / `find-bugs` · **P1**
- **精确位置**：`src-tauri/src/space_analysis/protection.rs:63-71`（`save_to`）、`L88-L122`（`Protection::from_list`, `is_protected`）、`L226-L259`（`space_protection_add`/`remove`）
- **问题现象与根因**：`from_list` 仅保存字面归一化路径，未解析 Junction/8.3 短路径/macOS `/var`→`/private/var`，扫描命中真实路径时会绕过保护；增删操作在 `spawn_blocking` 无锁并发且共享固定 `.tmp` 文件名，快速连续操作会丢更新或报错。
- **修复建议**：`from_list` 同时收录 `normalized(p)` 与 `canonicalize(p)` 的归一化路径；引入静态 `Mutex<()>` 串行化增删；`save_to` 使用 PID + 原子序号唯一临时文件名。
- **验收标准**：单测验证 Junction 路径加入保护后对真实目标路径返回 `true`；10 线程并发 `add` 不丢规则不报错。

---

### [BUG-101] `git.rs` 子进程 stdout/stderr 管道死锁，且 macOS 超时清理 `terminate_process_tree` 为空实现导致永久挂起
- **所属模块**：Desktop Backend (`src-tauri/`) — Git 命令执行器
- **维度 & 级别**：`find-bugs` · **P1**
- **精确位置**：`src-tauri/src/git.rs:2968-3001`（`run_output_with_input`）、`L3012-L3044`（`command_output_timeout`, `terminate_process_tree`）
- **问题现象与根因**：`Stdio::piped()` 仅轮询 `try_wait()`，退出后才 `wait_with_output()`，输出超管道缓冲（Windows ~4KB）即死锁至超时；非 Windows 下 `terminate_process_tree` 为空实现，后续 `child.wait()` 永久阻塞工作线程。
- **修复建议**：`spawn()` 后立即 `take()` `stdout`/`stderr` 双线程并发排空；超时先 `child.kill()`（Windows 保留 `taskkill /T /F`）再 `wait()` + `join()`。
- **验收标准**：单测验证 256KB 输出不死锁；超时子进程在 Windows/macOS 均在 1 秒内返回 `Err`。

---

## 3. P2 问题明细（缺陷 / 安全隐患 / 陷阱 / 性能热点）

### [SEC-108] `custom.rs` 存在换行注入、`import_merge` 零校验及明文凭据无脱敏备份
- **所属模块**：Desktop Backend (`src-tauri/`) — 自定义私有源与配置包导入
- **维度 & 级别**：`security-review` / `sharp-edges` · **P2**
- **精确位置**：`src-tauri/src/custom.rs:173-197`（`import_merge`）、`L282-L301`（`npmrc_set`）、`L329-L342`（`groovy_esc`, `toml_esc`, `write_file`）
- **问题现象与根因**：`groovy_esc`/`toml_esc`/`npmrc_set` 未拦截 `\r`/`\n`；`import_merge` 未校验 `tool`/`name`/`url` scheme；`custom.rs` 对含明文密码的 `credentials.toml`/`settings.xml`/`init.gradle`/`pip.ini`/`.npmrc` 直接明文备份到 backups 目录（可被 `backup_detail` 预览并传给 AI）。
- **修复建议**：统一拒绝 `url`/`username`/`password` 含 `\r`/`\n`；`import_merge` 复用 `import_preserve` 校验逻辑；凭据类文件备份前脱敏或跳过明文密码。
- **验收标准**：单测验证 `import_merge` 拒绝未知 `tool`/非法 scheme，含 `\n` 凭据被拒绝。

---

### [SEC-109] `sessions/footprint/cleanup.rs`（`footprint_execute`）绕过保护名单且并发互斥存在 TOCTOU
- **所属模块**：Desktop Backend (`src-tauri/`) — 会话足迹清理
- **维度 & 级别**：`security-review` / `find-bugs` · **P2**
- **精确位置**：`src-tauri/src/sessions/footprint/cleanup.rs:186-250`（`execute`）、`src-tauri/src/lib.rs:297-300`
- **问题现象与根因**：已注册 Tauri 命令 `footprint_execute` 未接入 `protection::current()`；检查 `job()` 与 `publish(&state)` 之间无原子锁，并发调用可起多线程。
- **修复建议**：接入 fail-closed `protection::current()` 校验；改用 `AtomicBool::compare_exchange`（对齐 `leftovers/clean.rs`）实现互斥。
- **验收标准**：单测验证保护名单内路径不被删除，名单损坏返回 `E_PROTECTION_DAMAGED`。

---

### [BUG-106] `backup.rs` `read_preview` 按字节索引 `truncate(6000)` 触发 UTF-8 截断 Panic
- **所属模块**：Desktop Backend (`src-tauri/`) — 备份预览
- **维度 & 级别**：`find-bugs` · **P2**
- **精确位置**：`src-tauri/src/backup.rs:322-334`（`read_preview`）
- **问题现象与根因**：当 6000 字节处落在中文等多字节 UTF-8 字符内部时，`String::truncate(6000)` 直接 `panic!`。
- **修复建议**：改为按字符边界截断（`floor_char_boundary(LIMIT)` 或 `while !text.is_char_boundary(end) { end -= 1; }`）。
- **验收标准**：单测构造 2001 个汉字（6003 字节）文件调用 `read_preview` 不 panic 且正常截断。

---

### [BUG-107] `custom.rs` `pip_ini` 漏调 `embed_creds`，且 Maven/Gradle `apply_auth` 覆写刚写入的代理与 `localRepository`
- **所属模块**：Desktop Backend (`src-tauri/`) — 私有源鉴权写入
- **维度 & 级别**：`find-bugs` · **P2**
- **精确位置**：`src-tauri/src/custom.rs:382-443`（`maven_settings`, `gradle_init`）、`L468-L481`（`pip_ini`）、`src-tauri/src/sources.rs:1450-L1464`（`apply_source`）
- **问题现象与根因**：`pip_ini` 直接拼接 `username:pass` 漏掉 URL 编码（密码含 `@:/#%` 即失效）；`apply_source` 先写代理与 `localRepository` 再调 `apply_auth`，后者整文件覆写 `settings.xml`/`init.gradle` 把代理与 `localRepository` 全抹掉。
- **修复建议**：`pip_ini` 改用已实现的 `embed_creds`；合并或保留 `settings.xml`/`init.gradle` 中已写入的代理与 `<localRepository>`。
- **验收标准**：单测验证特殊字符 pip 密码正确编码；带鉴权+代理的 Maven/Gradle 源同时保留凭据、代理与 `localRepository`。

---

### [BUG-102] `low_space/watch.rs` 取消清理存在启动窗口竞态
- **所属模块**：Desktop Backend (`src-tauri/`) — 低磁盘自动清理
- **维度 & 级别**：`find-bugs` · **P2**
- **精确位置**：`src-tauri/src/space_analysis/low_space/watch.rs:45-55`（`cancel`）、`L203-L206`（`clean`）、`L340-L350`（`check_now`）
- **问题现象与根因**：`check_now` 设 `BUSY = true` 并 `spawn` 后，`clean()` 内部才重置 `CANCEL = false`，启动瞬间点击取消会被覆盖丢失。
- **修复建议**：在 `BUSY.swap(true)` 成功且 `spawn` 之前重置 `CANCEL`，移除 `clean()` 内部重置。
- **验收标准**：模拟 `BUSY = true` 后立即 `cancel()` 再进入 `clean()`，清理立刻中止。

---

### [BUG-103] `compress.rs` 缺少并发互斥导致全局 `CANCEL`/临时文件冲突，且取消可误杀 `detect_tools()`
- **所属模块**：Desktop Backend (`src-tauri/`) — 媒体压缩
- **维度 & 级别**：`find-bugs` / `sharp-edges` · **P2**
- **精确位置**：`src-tauri/src/space_analysis/compress.rs:31`、`L160-L168`、`L824-L827`、`L926`、`L1034`、`L1231-L1298`
- **问题现象与根因**：无防重入锁导致共享 `CANCEL` 与 `stacker_sample_<pid>` 冲突；`detect_tools()` 误用会检查 `CANCEL` 的 `run()`，可能将空编码器能力永久缓存进 `static TOOLS`；`final_path` 999 次冲突后回退覆盖原文件；`audio_fits` 仅检第 1 条音轨却映射全部音轨。
- **修复建议**：加 `AtomicBool` 防重入（返回 `E_BUSY`）；`detect_tools` 不检查压缩 `CANCEL`；临时文件加递增序号；`final_path` 耗尽返回 `Err`；`audio_fits` 检查全部音轨。
- **验收标准**：并发调用返回 `E_BUSY`；`CANCEL = true` 时 `detect_tools()` 仍正常返回编码器列表。

---

### [BUG-104] 浏览器扩展分页循环遇空页可死循环；ChatGPT 过期 Bearer Token 永不刷新
- **所属模块**：Browser Extension (`extension/`)
- **维度 & 级别**：`find-bugs` · **P2**
- **精确位置**：`extension/src/lib/refresh.ts:13-23`、`extension/src/sites/chatgpt.ts:60-80`
- **问题现象与根因**：`refreshIndex` 无 `seenCursors` 与最大页数保护，空页重复 cursor 会死循环；`chatgpt.ts` 缓存 `token` 后遇 401 未清空重试 `/api/auth/session`。
- **修复建议**：`refresh.ts` 加 `seenCursors` 与 `MAX_PAGES = 500`；`chatgpt.ts` 401 时清 `token = null` 重试 1 次。
- **验收标准**：Vitest 单测覆盖空页重复 cursor 抛 `E_BROKEN` 与 ChatGPT 401 自动刷新重试成功。

---

### [SHARP-101] `sources.rs` `maven_apply` 整文件重写 `settings.xml`，静默丢弃原有 `<servers>`/`<profiles>`
- **所属模块**：Desktop Backend (`src-tauri/`) — Maven 换源
- **维度 & 级别**：`sharp-edges` · **P2**
- **精确位置**：`src-tauri/src/sources.rs:1019-1068`（`maven_settings_template`, `maven_apply`）
- **问题现象与根因**：换源或切回官方源会整文件覆写/删除 `~/.m2/settings.xml`，企业私服 `<servers>`/`<profiles>`/`<activeProfiles>` 静默丢失。
- **修复建议**：对非 Stacker 生成或含其他顶级节点的 `settings.xml` 原地更新 `<mirrors>`/`<proxies>`，切回官方源仅移除 Stacker 节点不删文件。
- **验收标准**：单测验证含 `<servers>`/`<profiles>` 的 `settings.xml` 换源并恢复官方后原配置完整保留。

---

### [PERF-101] 会话空间扫描热点：`links.rs` 冗余 `stat`、`slim.rs` 测图全量解码、`rollout.rs` `.zst` 解压无上限
- **所属模块**：Desktop Backend (`src-tauri/`) — 会话空间分析与瘦身
- **维度 & 级别**：`performance` / `find-bugs` · **P2**
- **精确位置**：`src-tauri/src/sessions/leftovers/links.rs:245-263`、`src-tauri/src/sessions/leftovers/slim.rs:243-286`、`src-tauri/src/sessions/rollout.rs:29-39`
- **问题现象与根因**：`links.rs` 未按父目录缓存 `project_of`，长会话触发数万次冗余 `stat`；`slim.rs` 测量阶段将整张数 MB Base64 截图全量解码只为读宽高；`rollout::open` 仍无 `.zst` 解压大小与单行长度上限，损坏/恶意 `.jsonl.zst` 可致 OOM。
- **修复建议**：`link()` 内按父目录缓存探测结果；`dimensions()` 对 PNG 仅解码前 32 字节 Base64 读 IHDR、JPEG 优先解码前 64KB；为 `rollout::open` 增加解压总量与单行长度上限。
- **验收标准**：单测验证 2,000 条同目录路径仅 1 次探测；PNG 测图无需全量解码；超限 `.zst` 返回错误不 OOM。

---

### [BUG-105] 前端 `SpacePanel.tsx` 存在 `load` 与 `askAi` 双异步竞态、刷新残留旧建议与渲染热点
- **所属模块**：Desktop Frontend (`src/`) — 会话空间面板
- **维度 & 级别**：`find-bugs` / `performance` · **P2**
- **精确位置**：`src/features/sessions/SpacePanel.tsx:38-49`（`load`）、`L78-L90`（`askAi`）、`L94`（`selectedBytes`）
- **问题现象与根因**：`load(refresh)` 与 `askAi()` 均缺少请求序号校验，慢旧响应后返回会覆盖新报告/污染 `verdicts` 与 `picked`；`selectedBytes` 未包裹 `useMemo`，每次交互都全量扁平化遍历。
- **修复建议**：引入 `loadSeq = useRef(0)` 同步守护 `load` 与 `askAi`；`load(true)` 成功后清空旧 `verdicts`；`selectedBytes` 包裹 `useMemo`。
- **验收标准**：`SpacePanel.test.tsx` 补乱序 Promise 测试，验证慢旧扫描与过期 `askAi` 均不污染新状态。

---

## 4. P3 问题明细（代码质量与轻量性能优化）

### [QUAL-101] `grok.ts` $O(N^2)$ 链去重、`speedtest_hosts` 无并发上限、核心文件持续超千行
- **所属模块**：跨端（`extension/` + `src-tauri/`）
- **维度 & 级别**：`code-review-and-quality` / `performance` · **P3**
- **精确位置**：`extension/src/sites/grok.ts:29-39`、`src-tauri/src/sources.rs:1861-1877`、`git.rs`（3,368 行）、`pyenv.rs`（2,750 行）、`sources.rs`（2,148 行）、`compress.rs`（1,546 行）
- **修复建议**：`grok.ts:34` 改用 `Set<string>`；`speedtest_hosts` 去重并限制最大并发（8–16 线程）；后续触碰超千行核心文件时按子域增量拆分。
- **验收标准**：`grok.test.ts` 通过；`speedtest_hosts` 传入大量或重复 host 时线程数受控。

---

## 5. 推荐修复批次路线图

1. **第 1 批（P1 安全与稳定性止血）**：
   - 备份/Python 安全组合：`SEC-106`（+ 顺带 `BUG-106`）、`SEC-101` + `SEC-107`
   - 磁盘保护与压缩安全组合：`SEC-102` + `SEC-103` + `SEC-105`（+ 顺带 `SEC-109`、`BUG-103`）
   - 源配置与 Git 稳定组合：`SEC-104`（+ 顺带 `SEC-108`、`BUG-107`、`SHARP-101`）、`BUG-101`
2. **第 2 批（P2 竞态与性能热点）**：
   - `PERF-101`（会话扫描 + `rollout.rs` `.zst` 上限）、`BUG-102`（`low_space` 取消竞态）、`BUG-104`（扩展分页与 ChatGPT Token）、`BUG-105`（`SpacePanel.tsx` 竞态与 `useMemo`）
3. **第 3 批（P3 质量打磨）**：
   - `QUAL-101`

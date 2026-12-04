# Stacker v0.3.6 审计结项（2026-12）

本次审计的原始报告见 [2026-12-stacker-audit-report.md](2026-12-stacker-audit-report.md)（审计基准 `cf5a9b5`，24 项，P0×2 / P1×12 / P2×8 / P3×2）。本文记录每一项怎么修的、怎么验的，以及审计后顺带解决的问题。

## 结论

- 24 项全部闭环；唯一没照报告做的是 QUAL-001 里「拆分 23 个超千行文件」，属于高风险重构，有意不做。
- 第三方复核（2026-12-03）确认 23 项完全闭环，指出 SEC-003 还有一处残余，已在 `b34886a` 修掉。
- 依赖漏洞：`cargo audit` 25 → 0（余 4 项允许的 unmaintained 提示），`npm audit` 28 → 0。
- 结项时检查全绿：Rust 761 测试、前端 541 测试、clippy `-D warnings`、typecheck、lint、check:i18n。

## 提交

| 提交 | 内容 |
|---|---|
| `d3e178c` | P0/P1 全部修复，升级有漏洞的依赖 |
| `aead6e6` | P2/P3 全部修复，清掉最后的依赖告警 |
| `1748aa9` | Tauri npm 包与 Rust crate 版本对齐（发版脚本拒绝次版本不一致） |
| `b34886a` | SEC-003 残余：`cmd /c start` 的窗口标题一律传空 |
| `c60e21c` | 自动清理：仍不够时清 2 小时没改动的临时文件 |
| `d2087fd` | 自动清理：进度长条、取消、缩短检查间隔 |

## 逐项处理

### P0

| 编号 | 问题 | 修法 |
|---|---|---|
| SEC-001 | UAC 助手的请求文件在等待 UAC 时可被篡改 | 请求 JSON 的 SHA-256 放在提权命令行上（别的程序改不了命令行），助手按实际读到的字节校验，不符退出码 3 并删文件；令牌改用 getrandom |
| SEC-002 | 会话迁移包导入 Zip Slip | `valid_session_id` 白名单（Codex、Claude 两条链路都校验）；`safe_join` 后再断言 `dest.starts_with(folder)` |

### P1

| 编号 | 问题 | 修法 |
|---|---|---|
| SEC-003 | cmd 终端启动器命令注入 | 值走 `envs`/`current_dir`，不进命令行；Git Bash 脚本固定，值从环境变量读；`cmd_text` 去掉 `"` `%`；`start` 标题一律为空（`b34886a`，有扫描源码的回归测试） |
| SEC-004 | 登录填充忽略协议和端口 | 匹配要求同协议同端口；HTTP 站点标 `insecure` |
| SEC-005 | 编辑器复制保密字段绕过安全剪贴板 | 统一走 `vault_copy_text` |
| SEC-006 | 删除保护可被 `..`、`\\?\`、父目录链接绕过 | 先规范化路径，canonicalize 后再比对保护目录，检查重解析点 |
| SEC-007 | macOS 锁屏不锁库，文件权限宽 | `CGSessionCopyCurrentDictionary` 判断锁屏；保管库和恢复密钥 `0o600` |
| SEC-008 | 提权扫描令牌可预测，DeepScan 不理取消 | 令牌用 `winadmin::request_id`，请求同样做摘要校验；DeepScan 轮询取消文件 |
| SEC-009 | 依赖 CVE | cargo update，zip 9、rusqlite 0.39、quick-xml 0.42、ssh-key 0.7；vitest 5 |
| BUG-001 | macOS 登录 Shell 管道死锁 | 读线程边读边等 |
| BUG-002 | `confirm_recovery` 过早 take | 写盘成功后才消费 |
| BUG-003 | 扩展批量删除弹窗卡转圈 | `start()` 捕获异常并复位 |
| CONFLICT-001 | 清理 Store 双击重入、监听泄漏、扫描竞态 | 防重入，过期响应丢弃 |
| CONFLICT-002 | 点任意按钮误触发保存登录 | 只认真正的提交 |

### P2 / P3

| 编号 | 问题 | 修法 |
|---|---|---|
| SEC-010 | macOS 更新暂存目录拼接未清洗的版本号 | 只接受纯版本号 |
| SEC-011 | 生产 CSP 带开发服务器，日志漏脱敏 `sk-` | localhost 移到 `devCsp`；`invoke.ts` 脱敏 `sk-` |
| BUG-004 | 多个保密字段规范化后同名互相覆盖 | 追加 `-{n}` 后缀 |
| BUG-005 | MV3 内存定时器丢失、搜索竞态 | `storage.session` + `alarms`；异步结果按序生效 |
| UX-001 | macOS 写着「Windows 凭据管理器」 | 桌面 `macWording` 统一替换，扩展按 `isMac()` 切换 |
| UX-002 | 键盘不可达、悬停才显示、破坏性操作无防呆 | 单选按钮、可见操作、Popconfirm、未保存确认 |
| UX-003 | 填充下拉 150ms 竞态 | `hideTimer` 管理 |
| QUAL-001 | DPAPI 封装重复 | 合并为 `dpapi.rs`（`CRYPTPROTECT_UI_FORBIDDEN`、zeroize）；巨型文件不拆 |
| QUAL-002 | `keychain::quoted` 不拒换行 | 拒绝控制字符 |
| UX-004 | 筛选表单缺标签、弹窗去掉焦点框 | 补 aria 标签与焦点样式 |

## 实机验证

- **Windows 虚拟机 192.168.139.103**（r83–r86 安装包）：伪造 `__syssetenv` 请求 → 退出码 3、文件删除、系统 Path 不变；伪造 `__space_helper` 请求 → 拒绝；未篡改的对照请求正常；恶意迁移包只导入正常会话、目录外无写入；点「是」后系统级切换与管理员扫描正常。
- **Mac mini**：clippy 无警告，173 个相关测试通过。

## 审计后顺带解决

- **自动清理没清掉 C 盘**：当天写入的 17 GB 临时文件（测试残留 9.6 GB、VS 安装包 4.45 GB）不满 7 天被留下。新增第 5 步：前四步清完仍不够时，清 2 小时没改动、没有程序在用的临时条目。
- **自动清理进度与取消**：清理时显示步骤、当前条目、已释放和百分比，边框流光；取消在手上这一项后停，后面的盘不再清，记录标「已取消」。
- **检查间隔**：启动 1 分钟后首查，之后每 2 分钟；同一块盘清完 10 分钟后、又用掉 512 MB 即可再清，否则每 2 小时重试。

## 留给以后

- 23 个超千行文件的拆分。
- `agents/install/vendor.rs` 直接执行厂商官方远程安装脚本，无哈希校验（产品策略问题，原报告未列为缺陷）。
- `space_analysis/compress.rs` 的 ffmpeg 参数与 `extension/src/sites/*` 的分页重试边界，原报告建议后续专项细查。

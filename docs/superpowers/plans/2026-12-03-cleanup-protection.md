# 磁盘清理保护名单 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 用户可以把路径或已识别的缓存类别加入保护名单，磁盘清理的所有删除入口（含空间不足自动清理）都不会删除受保护的内容。

**Architecture:** 新模块 `space_analysis/protection.rs` 负责名单读写和一个纯函数匹配器 `Protection`（类别在加载时展开成它的所有可能路径，所以匹配只看路径）。每个删除入口在删除前用新读到的 `Protection` 逐项检查；界面通过 `space_protection_marks` 命令按路径查询锁定状态，名单一改立即刷新，不需要重新扫描。

**Tech Stack:** Rust（Tauri 2 命令、serde、tempfile 测试）、React 19 + TypeScript、vitest。

**Spec:** `docs/superpowers/specs/2026-12-03-cleanup-protection-design.md`

**与设计稿的两处偏差（已在执行前告知用户）：**
1. 设计稿写"节点带 `protected` 字段"。改为界面调用 `space_protection_marks` 查询：名单变化后不必重扫，效果相同。
2. 项目垃圾清理（`project_junk::clean`）的界面在「会话数据」页。按"只管磁盘清理"的决定，只在后端删除前加检查（受保护项记为失败），不改那个页面的界面。

## Global Constraints

- 名单文件：`dirs::data_dir()/stacker/space-protection.json`（Windows 即 `%APPDATA%\stacker\space-protection.json`），与 `low-space.json` 同目录。
- 写入：先写同目录临时文件，再 `rename` 替换。
- 文件不存在 = 空名单；文件存在但解析失败 = `Err`，**绝不当作空名单**。
- 名单读取失败时：手动清理的所有删除命令返回错误，不删除任何东西；自动清理本轮跳过该磁盘并在运行记录里写一句说明。
- 命中规则：待删路径 = 受保护路径，或在其之内，或**包含**它；类别 = 该缓存规则的所有候选位置。比较不区分大小写，用 `file_removal::normalized`；同时检查 `canonicalize` 后的真实路径。
- 不支持通配规则；不新增风险级别。
- 透明压缩、「会话数据」页的「占用」清理不接入。
- 所有新增中文文案都要有英文（`npm run check:i18n` 通过）；页面与面板内容距边 15px。
- Rust 测试在 `src-tauri` 下运行 `cargo test --lib`；前端 `npm run test`、`npm run typecheck`、`npm run lint`（lint 若扫到 `.claude/worktrees` 则排除）。
- shell 里 `cd` 会触发 fnm 报错，用 `git -C` 和 `cargo --manifest-path`，不要 `cd`。

---

### Task 1: 保护名单核心模块

**Files:**
- Create: `src-tauri/src/space_analysis/protection.rs`
- Modify: `src-tauri/src/space_analysis/mod.rs`（加 `pub mod protection;`）
- Modify: `src-tauri/src/space_analysis/file_removal.rs:54`（`fn normalized` 改为 `pub(crate) fn normalized`）
- Modify: `src-tauri/src/space_analysis/known.rs`（新增两个公开函数）

**Interfaces:**
- Produces:
  - `protection::Rule { kind: RuleKind, value: String, note: Option<String>, added_at: u64 }`，`RuleKind::{Path, Category}`（serde camelCase，`"path"` / `"category"`）
  - `protection::ProtectionList { rules: Vec<Rule> }`
  - `protection::load_from(path: &Path) -> Result<ProtectionList, String>`；`protection::save_to(path: &Path, list: &ProtectionList) -> Result<(), String>`
  - `protection::load() -> Result<ProtectionList, String>`；`protection::save(&ProtectionList) -> Result<(), String>`
  - `protection::Protection`（`Clone, Debug, Default, Serialize, Deserialize`）：`Protection::from_list(&ProtectionList) -> Protection`、`Protection::is_protected(&self, path: &Path) -> bool`
  - `protection::current() -> Result<Protection, String>`（= `load().map(|l| Protection::from_list(&l))`）
  - `protection::REASON_PROTECTED: &str = "spaceAnalysis.cleanup.reason.protected"`
  - `known::protectable_categories() -> Vec<(String, String)>`（id, name_key）
  - `known::category_paths(id: &str) -> Vec<PathBuf>`

- [ ] **Step 1: 在 `known.rs` 加类别查询函数**

`known_cache_rules()` 在第 317 行，`with_mac_places` 在第 93 行。在 `known_candidates()` 之后加：

```rust
/// The rules a user can protect as a whole, as (id, name key), on this system.
pub fn protectable_categories() -> Vec<(String, String)> {
    platform_rules()
        .into_iter()
        .map(|rule| (rule.id.to_string(), rule.name_key.to_string()))
        .collect()
}

/// Every place a cache category may live, found or not: protecting a category protects all
/// of them, so a cache that moves (a new CARGO_HOME) stays protected.
pub fn category_paths(id: &str) -> Vec<PathBuf> {
    platform_rules()
        .into_iter()
        .filter(|rule| rule.id == id)
        .flat_map(|rule| rule.candidates)
        .collect()
}

fn platform_rules() -> Vec<KnownRule> {
    let mut rules = known_cache_rules();
    if cfg!(target_os = "macos") {
        with_mac_places(&mut rules);
    }
    rules
}
```

并把 `known_candidates()` 开头两行改为 `let rules = platform_rules();`（去掉 `mut` 和 `if cfg!` 块），行为不变。

- [ ] **Step 2: 写失败测试**

创建 `src-tauri/src/space_analysis/protection.rs`，先只放测试模块和空壳（让编译通过需要 Step 3 的类型，所以测试与实现同文件，先写测试再写实现，运行时应因 `todo!()` 失败）：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn list(rules: Vec<Rule>) -> ProtectionList {
        ProtectionList { rules }
    }

    fn path_rule(value: &str) -> Rule {
        Rule { kind: RuleKind::Path, value: value.into(), note: None, added_at: 0 }
    }

    #[test]
    fn a_path_protects_itself_and_what_is_inside_case_insensitively() {
        let p = Protection::from_list(&list(vec![path_rule(r"D:\Work\Legacy")]));
        assert!(p.is_protected(Path::new(r"d:\work\legacy")));
        assert!(p.is_protected(Path::new(r"D:\Work\Legacy\node_modules")));
        assert!(!p.is_protected(Path::new(r"D:\Work\LegacyOther")));
        assert!(!p.is_protected(Path::new(r"D:\Work\Other")));
    }

    #[test]
    fn a_folder_that_contains_a_protected_path_is_protected() {
        let p = Protection::from_list(&list(vec![path_rule(r"D:\app\node_modules\foo")]));
        assert!(p.is_protected(Path::new(r"D:\app\node_modules")));
        assert!(p.is_protected(Path::new(r"D:\app")));
        assert!(!p.is_protected(Path::new(r"D:\app\target")));
    }

    #[test]
    fn a_category_protects_every_place_its_cache_may_live() {
        let rule = Rule { kind: RuleKind::Category, value: "cargo".into(), note: None, added_at: 0 };
        let p = Protection::from_list(&list(vec![rule]));
        for place in crate::space_analysis::known::category_paths("cargo") {
            assert!(p.is_protected(&place), "{place:?}");
        }
    }

    #[test]
    fn an_unknown_category_protects_nothing() {
        let rule = Rule { kind: RuleKind::Category, value: "nope".into(), note: None, added_at: 0 };
        let p = Protection::from_list(&list(vec![rule]));
        assert!(!p.is_protected(Path::new(r"C:\anything")));
    }

    #[test]
    fn a_missing_file_is_an_empty_list() {
        let temp = tempfile::tempdir().unwrap();
        let loaded = load_from(&temp.path().join("space-protection.json")).unwrap();
        assert!(loaded.rules.is_empty());
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_list() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("space-protection.json");
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(load_from(&file).is_err());
    }

    #[test]
    fn saving_then_loading_round_trips() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sub").join("space-protection.json");
        let saved = list(vec![path_rule(r"D:\keep")]);
        save_to(&file, &saved).unwrap();
        assert_eq!(load_from(&file).unwrap(), saved);
        assert!(!file.with_extension("json.tmp").exists());
    }

    #[test]
    fn an_empty_protection_protects_nothing() {
        assert!(!Protection::default().is_protected(&PathBuf::from(r"C:\x")));
    }
}
```

- [ ] **Step 3: 写实现（放在测试模块之上）**

```rust
//! What the user told Stacker never to clean: folders and files by path, and whole cache
//! categories. Every deleting path of the disk cleanup checks it right before it deletes.
//! A list that cannot be read stops the cleanup; it is never taken for an empty one.

use super::file_removal::normalized;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const REASON_PROTECTED: &str = "spaceAnalysis.cleanup.reason.protected";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleKind {
    Path,
    Category,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub kind: RuleKind,
    /// A path as the user picked it, or a known cache id such as `cargo`.
    pub value: String,
    #[serde(default)]
    pub note: Option<String>,
    /// Unix seconds.
    #[serde(default)]
    pub added_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionList {
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[cfg(test)]
fn file() -> PathBuf {
    std::env::temp_dir()
        .join(format!("stacker-test-{}", std::process::id()))
        .join("space-protection.json")
}

#[cfg(not(test))]
fn file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stacker")
        .join("space-protection.json")
}

pub fn load_from(path: &Path) -> Result<ProtectionList, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("E_PROTECTION_DAMAGED: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ProtectionList::default()),
        Err(error) => Err(format!("E_PROTECTION_UNREADABLE: {error}")),
    }
}

pub fn save_to(path: &Path, list: &ProtectionList) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, path).map_err(|e| e.to_string())
}

pub fn load() -> Result<ProtectionList, String> {
    load_from(&file())
}

pub fn save(list: &ProtectionList) -> Result<(), String> {
    save_to(&file(), list)
}

/// The list as places: categories turned into every location their cache may have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    places: Vec<String>,
}

impl Protection {
    pub fn from_list(list: &ProtectionList) -> Self {
        let mut places = Vec::new();
        for rule in &list.rules {
            match rule.kind {
                RuleKind::Path => places.push(normalized(Path::new(&rule.value))),
                RuleKind::Category => places.extend(
                    super::known::category_paths(&rule.value)
                        .iter()
                        .map(|path| normalized(path)),
                ),
            }
        }
        places.retain(|place| !place.is_empty());
        places.sort();
        places.dedup();
        Self { places }
    }

    /// Whether deleting `path` would touch something protected: it is a protected place,
    /// lies inside one, or holds one. Links are followed too, so a junction cannot lead a
    /// cleanup into a protected folder.
    pub fn is_protected(&self, path: &Path) -> bool {
        if self.places.is_empty() {
            return false;
        }
        let hit = |p: &str| {
            self.places.iter().any(|place| {
                p == place
                    || p.starts_with(&format!("{place}\\"))
                    || place.starts_with(&format!("{p}\\"))
            })
        };
        hit(&normalized(path))
            || std::fs::canonicalize(path).is_ok_and(|real| hit(&normalized(&real)))
    }
}

/// The list as it is on disk now, as places.
pub fn current() -> Result<Protection, String> {
    load().map(|list| Protection::from_list(&list))
}
```

注意：`normalized` 会把 `/` 换成 `\` 并转小写，macOS 路径同样适用。

- [ ] **Step 4: 注册模块、公开 `normalized`**

`space_analysis/mod.rs` 的 `pub mod monitor;` 之后加 `pub mod protection;`。`file_removal.rs` 第 54 行 `fn normalized` 前加 `pub(crate)`。

- [ ] **Step 5: 运行测试**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib space_analysis::protection`
Expected: 8 passed

- [ ] **Step 6: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/space_analysis/protection.rs src-tauri/src/space_analysis/mod.rs src-tauri/src/space_analysis/file_removal.rs src-tauri/src/space_analysis/known.rs
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): a protection list the disk cleanup must not touch"
```

---

### Task 2: 保护名单的 Tauri 命令

**Files:**
- Modify: `src-tauri/src/space_analysis/protection.rs`（加命令与纯函数编辑操作）
- Modify: `src-tauri/src/lib.rs`（`invoke_handler` 中 `space_protected_paths` 附近注册）

**Interfaces:**
- Consumes: Task 1 全部。
- Produces（前端依赖这些名字和形状）：
  - `space_protection_list() -> Result<ProtectionView, String>`；`ProtectionView { rules: Vec<RuleView>, categories: Vec<CategoryView> }`，`RuleView { kind, value, note, addedAt, missing: bool }`，`CategoryView { id, nameKey }`
  - `space_protection_add(kind: RuleKind, value: String, note: Option<String>) -> Result<ProtectionView, String>`
  - `space_protection_remove(kind: RuleKind, value: String) -> Result<ProtectionView, String>`
  - `space_protection_marks(paths: Vec<String>) -> Result<Vec<bool>, String>`（名单损坏时 `Err`）
  - 纯函数 `with_rule(list, rule) -> ProtectionList`、`without_rule(list, kind, value) -> ProtectionList`

- [ ] **Step 1: 写失败测试（加到 Task 1 的 tests 模块）**

```rust
    #[test]
    fn adding_the_same_rule_twice_keeps_one() {
        let once = with_rule(ProtectionList::default(), path_rule(r"D:\keep"));
        let twice = with_rule(once.clone(), path_rule(r"d:\KEEP\"));
        assert_eq!(twice.rules.len(), 1);
    }

    #[test]
    fn removing_a_rule_matches_its_path_however_it_is_written() {
        let list = with_rule(ProtectionList::default(), path_rule(r"D:\keep"));
        let list = without_rule(list, RuleKind::Path, r"d:\Keep\");
        assert!(list.rules.is_empty());
    }

    #[test]
    fn an_unknown_category_cannot_be_added() {
        assert!(check_rule(RuleKind::Category, "nope").is_err());
        assert!(check_rule(RuleKind::Category, "cargo").is_ok());
        assert!(check_rule(RuleKind::Path, "").is_err());
    }
```

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib space_analysis::protection`
Expected: 编译失败，`with_rule` / `without_rule` / `check_rule` 未定义。

- [ ] **Step 2: 实现**

```rust
fn same_rule(rule: &Rule, kind: RuleKind, value: &str) -> bool {
    rule.kind == kind
        && match kind {
            RuleKind::Path => normalized(Path::new(&rule.value)) == normalized(Path::new(value)),
            RuleKind::Category => rule.value == value,
        }
}

pub fn with_rule(mut list: ProtectionList, rule: Rule) -> ProtectionList {
    if !list.rules.iter().any(|r| same_rule(r, rule.kind, &rule.value)) {
        list.rules.push(rule);
    }
    list
}

pub fn without_rule(mut list: ProtectionList, kind: RuleKind, value: &str) -> ProtectionList {
    list.rules.retain(|r| !same_rule(r, kind, value));
    list
}

pub fn check_rule(kind: RuleKind, value: &str) -> Result<(), String> {
    match kind {
        RuleKind::Path if value.trim().is_empty() => Err("E_REQUEST".into()),
        RuleKind::Category
            if !super::known::protectable_categories().iter().any(|(id, _)| id == value) =>
        {
            Err("E_REQUEST".into())
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleView {
    pub kind: RuleKind,
    pub value: String,
    pub note: Option<String>,
    pub added_at: u64,
    /// A path rule whose folder or file is no longer there.
    pub missing: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryView {
    pub id: String,
    pub name_key: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionView {
    pub rules: Vec<RuleView>,
    pub categories: Vec<CategoryView>,
}

fn view(list: &ProtectionList) -> ProtectionView {
    ProtectionView {
        rules: list
            .rules
            .iter()
            .map(|rule| RuleView {
                kind: rule.kind,
                value: rule.value.clone(),
                note: rule.note.clone(),
                added_at: rule.added_at,
                missing: rule.kind == RuleKind::Path && !Path::new(&rule.value).exists(),
            })
            .collect(),
        categories: super::known::protectable_categories()
            .into_iter()
            .map(|(id, name_key)| CategoryView { id, name_key })
            .collect(),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn space_protection_list() -> Result<ProtectionView, String> {
    blocking(|| load().map(|list| view(&list))).await
}

#[tauri::command]
pub async fn space_protection_add(
    kind: RuleKind,
    value: String,
    note: Option<String>,
) -> Result<ProtectionView, String> {
    blocking(move || {
        check_rule(kind, &value)?;
        let rule = Rule {
            kind,
            value,
            note: note.filter(|n| !n.trim().is_empty()),
            added_at: crate::sessions::now(),
        };
        let list = with_rule(load()?, rule);
        save(&list)?;
        Ok(view(&list))
    })
    .await
}

#[tauri::command]
pub async fn space_protection_remove(kind: RuleKind, value: String) -> Result<ProtectionView, String> {
    blocking(move || {
        let list = without_rule(load()?, kind, &value);
        save(&list)?;
        Ok(view(&list))
    })
    .await
}

/// Which of these paths the list protects; an error when the list cannot be read, so the
/// page locks every cleanup instead of offering everything.
#[tauri::command]
pub async fn space_protection_marks(paths: Vec<String>) -> Result<Vec<bool>, String> {
    blocking(move || {
        let protection = current()?;
        Ok(paths.iter().map(|p| protection.is_protected(Path::new(p))).collect())
    })
    .await
}
```

注意 `add` / `remove` 在名单损坏时 `load()?` 返回错误，不会用空名单覆盖损坏的文件。

- [ ] **Step 3: 注册命令**

`src-tauri/src/lib.rs` 第 432 行 `space_analysis::file_removal::space_protected_paths,` 之后加：

```rust
            space_analysis::protection::space_protection_list,
            space_analysis::protection::space_protection_add,
            space_analysis::protection::space_protection_remove,
            space_analysis::protection::space_protection_marks,
```

- [ ] **Step 4: 运行测试与编译**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib space_analysis::protection`
Expected: 11 passed

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/space_analysis/protection.rs src-tauri/src/lib.rs
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): commands to list, add, remove and check protected places"
```

---

### Task 3: 手动清理计划（深度扫描产物与快速扫描缓存计划）

**Files:**
- Modify: `src-tauri/src/space_analysis/cleanup_plan.rs`（`StoredCleanupPlan` 加字段、`PlanError::Protected`、两个 `build_*_plan_record` 收 `&Protection`）
- Modify: `src-tauri/src/space_analysis/cleanup_tasks.rs`（`execute_plan` 逐项检查）
- Modify: `src-tauri/src/space_analysis/tasks.rs`（`create_cleanup_plan` 传入 `protection::current()?`）
- Modify: `src-tauri/src/space_analysis/mod.rs`（`space_cleanup_start` 在执行前装入新读的名单）

**Interfaces:**
- Consumes: `protection::{Protection, current, REASON_PROTECTED}`
- Produces: `StoredCleanupPlan.protection: Protection`（`#[serde(default)]`，随计划一起交给提权助手进程，助手不读用户目录）；`PlanError::Protected(String)`

- [ ] **Step 1: 写失败测试（`cleanup_tasks.rs` tests 模块）**

```rust
    #[test]
    fn a_protected_item_is_skipped_even_when_the_plan_predates_the_protection() {
        let temp = tempfile::tempdir().unwrap();
        let mut plan = rust_plan(temp.path(), &["target"]);
        let list = crate::space_analysis::protection::ProtectionList {
            rules: vec![crate::space_analysis::protection::Rule {
                kind: crate::space_analysis::protection::RuleKind::Path,
                value: temp.path().join("target").to_string_lossy().into_owned(),
                note: None,
                added_at: 0,
            }],
        };
        plan.protection = crate::space_analysis::protection::Protection::from_list(&list);

        let result = execute_plan("cleanup-1", plan, &CancellationToken::default(), |_, _, _| {});

        assert_eq!(result.items[0].state, CleanupItemState::Skipped);
        assert_eq!(
            result.items[0].reason_key.as_deref(),
            Some(crate::space_analysis::protection::REASON_PROTECTED)
        );
        assert!(temp.path().join("target").exists());
    }
```

并在 `cleanup_plan.rs` 的 tests 模块（第 ~380 行起，已有 `build_deep_plan` 测试）加：

```rust
    #[test]
    fn a_plan_with_a_protected_item_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("Cargo.toml"), b"[package]").unwrap();
        std::fs::create_dir_all(temp.path().join("target")).unwrap();
        std::fs::write(temp.path().join("target").join("a.bin"), vec![1u8; 4096]).unwrap();
        let result = crate::space_analysis::walker::build_indexed_result(
            &[temp.path().to_path_buf()],
            &crate::space_analysis::walker::CancellationToken::default(),
            |_| {},
        )
        .unwrap();
        let root = result.summary().root_nodes[0].clone();
        let target = result
            .children(&root.node_id, 0, 100)
            .unwrap()
            .items
            .into_iter()
            .find(|n| n.name == "target")
            .unwrap();
        let protection = crate::space_analysis::protection::Protection::from_list(
            &crate::space_analysis::protection::ProtectionList {
                rules: vec![crate::space_analysis::protection::Rule {
                    kind: crate::space_analysis::protection::RuleKind::Path,
                    value: target.path.clone(),
                    note: None,
                    added_at: 0,
                }],
            },
        );
        let error = build_deep_plan_record(&result, "scan-1", "plan-1".into(), &[target.node_id.clone()], &protection)
            .unwrap_err();
        assert_eq!(error, PlanError::Protected(target.node_id));
    }
```

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib space_analysis::cleanup_`
Expected: 编译失败（`protection` 字段、`PlanError::Protected`、多出的参数都不存在）。

- [ ] **Step 2: 改 `cleanup_plan.rs`**

1. `PlanError` 加变体 `Protected(String),`；`Display` 加分支：
   ```rust
   Self::Protected(node_id) => write!(formatter, "Cleanup item {node_id} is on the protection list."),
   ```
2. `StoredCleanupPlan` 加：
   ```rust
       /// The protection list as it was when the cleanup started; the elevated helper checks
       /// against this copy, since it may not see the user's own data folder.
       #[serde(default)]
       pub(crate) protection: super::protection::Protection,
   ```
3. `build_deep_plan_record` 与 `build_quick_plan_record` 都加最后一个参数 `protection: &super::protection::Protection`。在各自 `for node_id in node_ids` 循环里，取得路径之后（deep：`indexed.node.path`；quick：`candidate.path`）、`items.push` 之前加：
   ```rust
   if protection.is_protected(Path::new(&indexed.node.path)) {   // quick 版用 &candidate.path
       return Err(PlanError::Protected(node_id.clone()));
   }
   ```
4. 两处 `Ok(StoredCleanupPlan { plan: ..., validation, })` 加 `protection: protection.clone(),`。
5. 两个 `#[cfg(test)]` 包装函数 `build_deep_plan` / `build_quick_plan` 调用时传 `&Default::default()`。

- [ ] **Step 3: 改 `execute_plan`（`cleanup_tasks.rs:392`）**

在循环里 `let Some(validation) = ...` 之前加：

```rust
        if stored.protection.is_protected(Path::new(&plan_item.path)) {
            result.state = CleanupItemState::Skipped;
            result.reason_key = Some(super::protection::REASON_PROTECTED.into());
            items.push(result);
            if let Some(item) = items.last() {
                item_completed(item, index + 1, total_released);
            }
            continue;
        }
```

- [ ] **Step 4: 改调用方**

1. `tasks.rs` 中调用 `build_deep_plan_record(` 和 `build_quick_plan_record(` 的地方（用 `grep -n "build_.*_plan_record" src-tauri/src/space_analysis/tasks.rs` 找），先 `let protection = super::protection::current()?;`（错误类型是 `String`，与 `create_cleanup_plan` 返回类型一致），再把 `&protection` 作为最后一个参数传入。
2. `mod.rs` 的 `space_cleanup_start`：在 `let plan = app.state::<SpaceTaskManager>().cleanup_plan_record(&plan_id)?;` 改为
   ```rust
   let mut plan = app
       .state::<SpaceTaskManager>()
       .cleanup_plan_record(&plan_id)?;
   // Read now, not when the plan was made: protection added since must still hold.
   plan.protection = protection::current()?;
   ```
   并在该文件顶部 `pub mod protection;` 已有的前提下可直接用 `protection::current()`。
3. 修复 `cleanup_tasks.rs` 测试里 `rust_plan` 的 `build_deep_plan_record(...)` 调用，最后加 `&Default::default()`；其他测试中构造 `StoredCleanupPlan {..}` 的地方（`grep -n "StoredCleanupPlan {" src-tauri/src`）加 `protection: Default::default(),`。

- [ ] **Step 5: 运行测试**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib space_analysis`
Expected: 全部通过，包括两条新测试。

- [ ] **Step 6: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/space_analysis
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): cleanup plans refuse and skip protected items"
```

---

### Task 4: 缓存清理命令（快速扫描列表、总览一键清理、按未访问时长清理）

**Files:**
- Modify: `src-tauri/src/cleanup.rs`

**Interfaces:**
- Consumes: `protection::{Protection, current}`
- Produces: `delete_known_paths(paths: Vec<String>, protection: &Protection) -> Result<u64, String>`（受保护路径静默跳过，不报错，因为界面已锁住它们；总览的一键清理也走这里）

- [ ] **Step 1: 写失败测试（`cleanup.rs` 末尾若无 tests 模块则新建）**

`delete_known_paths` 依赖真实的已知缓存扫描，不适合单测；把跳过逻辑抽成纯函数测：

```rust
#[cfg(test)]
mod protection_tests {
    use super::*;
    use crate::space_analysis::protection::{Protection, ProtectionList, Rule, RuleKind};

    #[test]
    fn protected_paths_are_dropped_before_deleting() {
        let protection = Protection::from_list(&ProtectionList {
            rules: vec![Rule { kind: RuleKind::Path, value: r"C:\cache\cargo".into(), note: None, added_at: 0 }],
        });
        let kept = unprotected(vec![r"C:\cache\cargo".into(), r"C:\cache\npm".into()], &protection);
        assert_eq!(kept, vec![r"C:\cache\npm".to_string()]);
    }
}
```

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib protection_tests`
Expected: 编译失败，`unprotected` 未定义。

- [ ] **Step 2: 实现**

```rust
use crate::space_analysis::protection::{self, Protection};

fn unprotected(paths: Vec<String>, protection: &Protection) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !protection.is_protected(Path::new(path)))
        .collect()
}
```

`delete_known_paths` 签名改为 `fn delete_known_paths(paths: Vec<String>, protection: &Protection) -> Result<u64, String>`，函数第一行加 `let paths = unprotected(paths, protection);`。三个调用方（`cleanup_delete`、`cleanup_delete_safe`、`cleanup_delete_category`）的闭包内先 `let protection = protection::current()?;`，再传 `&protection`。

`delete_aged`：在 `if !is_known(&path)? {` 之前加：

```rust
    if protection::current()?.is_protected(Path::new(&path)) {
        return Err(format!("该路径在保护名单里：{path}"));
    }
```

- [ ] **Step 3: 运行测试**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib`
Expected: 全部通过。

- [ ] **Step 4: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/cleanup.rs
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): cache cleanups leave protected caches alone"
```

---

### Task 5: 大文件 / 重复文件 / 删除项目文件夹，以及项目垃圾清理

**Files:**
- Modify: `src-tauri/src/space_analysis/file_removal.rs`
- Modify: `src-tauri/src/project_junk.rs`

**Interfaces:**
- Consumes: `protection::{Protection, current}`
- Produces: 失败原因新值 `"userProtected"`（前端 Task 8 显示）；`remove(files, permanent)` 与 `remove_folders(folders, permanent)` 的公开签名不变，内部改调 `remove_with(files, &Protection, permanent)` / `remove_folders_with(folders, &Protection, permanent)`；`project_junk::clean` 签名不变，内部调用 `clean_with(root, ids, &Protection)`

- [ ] **Step 1: 写失败测试（`file_removal.rs` tests 模块）**

```rust
    #[test]
    fn a_protected_file_is_not_removed() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("keep.bin");
        std::fs::write(&file, vec![1u8; 10]).unwrap();
        let protection = crate::space_analysis::protection::Protection::from_list(
            &crate::space_analysis::protection::ProtectionList {
                rules: vec![crate::space_analysis::protection::Rule {
                    kind: crate::space_analysis::protection::RuleKind::Path,
                    value: temp.path().to_string_lossy().into_owned(),
                    note: None,
                    added_at: 0,
                }],
            },
        );
        let result = remove_with(
            &[FileToRemove { path: file.to_string_lossy().into_owned(), bytes: 10 }],
            &protection,
            true,
        );
        assert_eq!(result.removed, 0);
        assert_eq!(result.failures[0].reason, "userProtected");
        assert!(file.exists());
    }
```

`project_junk.rs` tests 模块加（文件内已有用 `tempfile` 搭 Node 项目的测试，照它的方式建 `package.json` 与 `node_modules`）：

```rust
    #[test]
    fn a_protected_item_stays_and_is_reported_as_failed() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("package.json"), b"{}").unwrap();
        std::fs::create_dir_all(temp.path().join("node_modules").join("x")).unwrap();
        std::fs::write(temp.path().join("node_modules").join("x").join("a.js"), b"1").unwrap();
        let report = scan(temp.path()).unwrap();
        let id = report.items.iter().find(|i| i.path.ends_with("node_modules")).unwrap().id.clone();
        let protection = crate::space_analysis::protection::Protection::from_list(
            &crate::space_analysis::protection::ProtectionList {
                rules: vec![crate::space_analysis::protection::Rule {
                    kind: crate::space_analysis::protection::RuleKind::Path,
                    value: temp.path().join("node_modules").to_string_lossy().into_owned(),
                    note: None,
                    added_at: 0,
                }],
            },
        );
        let cleaned = clean_with(temp.path(), &[id.clone()], &protection).unwrap();
        assert_eq!(cleaned.failed, vec![id]);
        assert!(temp.path().join("node_modules").exists());
    }
```

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib -- a_protected`
Expected: 编译失败（`remove_with`、`clean_with` 未定义）。

- [ ] **Step 2: 实现 `file_removal.rs`**

1. `remove_one` 加参数 `protection: &super::protection::Protection`，在现有 `is_protected_with` 检查之后加：
   ```rust
       if protection.is_protected(path) {
           return Err(fail("userProtected"));
       }
   ```
2. 把 `pub fn remove(files, permanent)` 的函数体移到 `pub(crate) fn remove_with(files: &[FileToRemove], protection: &super::protection::Protection, permanent: bool) -> RemovalResult`，循环里 `remove_one(file, &roots, protection, permanent)`。
3. `remove` 改为：
   ```rust
   pub fn remove(files: &[FileToRemove], permanent: bool) -> RemovalResult {
       match super::protection::current() {
           Ok(protection) => remove_with(files, &protection, permanent),
           Err(_) => refused(files),
       }
   }

   /// The list could not be read: nothing goes, and each item says so.
   fn refused(items: &[FileToRemove]) -> RemovalResult {
       RemovalResult {
           removed: 0,
           released_bytes: 0,
           failures: items
               .iter()
               .map(|item| RemovalFailure { path: item.path.clone(), reason: "protectionUnreadable".into() })
               .collect(),
       }
   }
   ```
4. `remove_folders` 同样拆出 `remove_folders_with(folders, protection, permanent)`；`remove_folder(&folder.path, &roots, home, permanent)` 调用前加：
   ```rust
           if protection.is_protected(Path::new(&folder.path)) {
               let failure = RemovalFailure { path: folder.path.clone(), reason: "userProtected".into() };
               history.push(super::history::HistoryItem {
                   path: folder.path.clone(),
                   state: CleanupItemState::Skipped,
                   released_bytes: 0,
                   reason_key: Some(failure.reason.clone()),
               });
               result.failures.push(failure);
               continue;
           }
   ```
   `remove_folders` 包装同 3（读不到名单时返回 `refused(folders)`）。

- [ ] **Step 3: 实现 `project_junk.rs`**

把 `pub fn clean` 的函数体移到 `pub(crate) fn clean_with(root: &Path, ids: &[String], protection: &crate::space_analysis::protection::Protection) -> Result<JunkCleaned, String>`，在 `if !path.starts_with(root) || is_link(&path)` 条件里加 `|| protection.is_protected(&path)`。`clean` 改为：

```rust
pub fn clean(root: &Path, ids: &[String]) -> Result<JunkCleaned, String> {
    let protection = crate::space_analysis::protection::current()?;
    clean_with(root, ids, &protection)
}
```

- [ ] **Step 4: 运行测试**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib`
Expected: 全部通过。

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/space_analysis/file_removal.rs src-tauri/src/project_junk.rs
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): file, folder and project-junk removal skip protected places"
```

---

### Task 6: 空间不足自动清理

**Files:**
- Modify: `src-tauri/src/space_analysis/low_space/run.rs`
- Modify: `src-tauri/src/space_analysis/low_space/watch.rs`
- Modify: `src-tauri/src/space_analysis/low_space/remove.rs`（加原因常量）
- Test: `src-tauri/src/space_analysis/low_space/tests.rs`

**Interfaces:**
- Consumes: `protection::{Protection, current, REASON_PROTECTED}`
- Produces: `run::screen(candidates: Vec<Candidate>, protection: &Protection) -> (Vec<Candidate>, usize)`；`System` 新字段 `protection: Protection` 与 `skipped: Cell<usize>`，`System::new` 多一个 `protection` 参数；`System::skipped_protected(&self) -> usize`

- [ ] **Step 1: 写失败测试（`low_space/tests.rs`）**

先看该文件已有的 `Candidate` 构造辅助函数（`grep -n "fn candidate\|Candidate {" src-tauri/src/space_analysis/low_space/tests.rs`），沿用它；若没有，用下面的：

```rust
#[test]
fn protected_candidates_are_screened_out_and_counted() {
    use crate::space_analysis::protection::{Protection, ProtectionList, Rule, RuleKind};
    let make = |path: &str| Candidate {
        step: Step::Caches,
        path: PathBuf::from(path),
        removal: Removal::Contents,
        bytes: 10,
        label: "x".into(),
        newest: 0,
    };
    let protection = Protection::from_list(&ProtectionList {
        rules: vec![Rule { kind: RuleKind::Path, value: r"D:\keep".into(), note: None, added_at: 0 }],
    });
    let (kept, skipped) = super::run::screen(
        vec![make(r"D:\keep\target"), make(r"D:\other\target"), make(r"D:\")],
        &protection,
    );
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].path, PathBuf::from(r"D:\other\target"));
    assert_eq!(skipped, 2);
}
```

（`Removal` 的变体名以 `model.rs` 为准，`grep -n "pub enum Removal" -A8 src-tauri/src/space_analysis/low_space/model.rs`；挑一个不带参数的变体。）

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib low_space::tests::protected`
Expected: 编译失败，`screen` 未定义。

- [ ] **Step 2: 实现 `run.rs`**

```rust
use crate::space_analysis::protection::Protection;

/// Drops what the protection list covers, and says how many went.
pub fn screen(candidates: Vec<Candidate>, protection: &Protection) -> (Vec<Candidate>, usize) {
    let before = candidates.len();
    let kept: Vec<Candidate> = candidates
        .into_iter()
        .filter(|c| !protection.is_protected(&c.path))
        .collect();
    let skipped = before - kept.len();
    (kept, skipped)
}
```

`System` 加字段 `protection: Protection,` 和 `skipped: Cell<usize>,`；`System::new` 末尾加参数 `protection: Protection`，初始化 `protection, skipped: Cell::new(0),`。加方法：

```rust
    pub fn skipped_protected(&self) -> usize {
        self.skipped.get()
    }
```

`impl Source for System` 的 `candidates`：在 `let mut found = find::without_nested(found);` 之前加：

```rust
        let (found, skipped) = screen(found, &self.protection);
        self.skipped.set(self.skipped.get() + skipped);
```

`remove`：函数开头加（删除前再读一次名单；读不到也不删）：

```rust
        let still_free = crate::space_analysis::protection::current()
            .is_ok_and(|p| !p.is_protected(&candidate.path));
        if !still_free {
            return Removed { bytes: 0, reason: Some(crate::space_analysis::protection::REASON_PROTECTED) };
        }
```

（`Removed` 的字段是 `pub`，可以直接构造。）

- [ ] **Step 3: 实现 `watch.rs`**

在文件顶部常量区（第 33 行 `NO_ADMIN` 旁）加：

```rust
const PROTECTION_UNREADABLE: &str = "保护名单读取失败，这个磁盘本轮没有清理";
```

`clean()` 的循环里，在 `let on_progress = ...` 之前加：

```rust
        let protection = match crate::space_analysis::protection::current() {
            Ok(protection) => protection,
            Err(error) => {
                log::warn!("low-space cleanup skipped {}: {error}", disk.root);
                let now = crate::sessions::now();
                let record = RunRecord {
                    drive: disk.root.clone(),
                    at: now,
                    finished_at: now,
                    total: disk.total,
                    free_before: disk.free,
                    free_after: disk.free,
                    freed: 0,
                    manual,
                    steps: Vec::new(),
                    notes: vec![PROTECTION_UNREADABLE.into()],
                    cancelled: false,
                };
                settings::remember(record.clone());
                let _ = app.emit(EVENT, &record);
                continue;
            }
        };
```

（若 `RunRecord` 未在 `watch.rs` 引入，补 `use super::model::RunRecord;`。）`System::new(...)` 调用加最后一个参数 `protection`。`run::run_disk(...)` 之后、`system_temp_here` 之前加：

```rust
        let skipped = source.skipped_protected();
        if skipped > 0 {
            record.notes.push(format!("{skipped} 项在保护名单里，已跳过"));
        }
```

- [ ] **Step 4: 运行测试与预演**

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib low_space`
Expected: 全部通过。

Run: `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib live_low_space_plan -- --ignored --nocapture`
Expected: 正常输出计划；逐条读路径，确认与改动前一致（用户名单为空时不应有变化）。若该预演测试直接调用 `System::new`，同步补上 `protection` 参数（用 `protection::current().unwrap_or_default()` 只在这个 ignored 测试里）。

- [ ] **Step 5: Commit**

```bash
git -C D:/Projects/rust/envswitch add src-tauri/src/space_analysis/low_space
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): low-space cleanup honours the protection list"
```

---

### Task 7: 前端名单数据层与管理弹窗

**Files:**
- Create: `src/features/space-analysis/protection.ts`
- Create: `src/features/space-analysis/protection.test.ts`
- Create: `src/features/space-analysis/components/ProtectionModal.tsx`
- Modify: `src/features/space-analysis/components/ScanLauncher.tsx:165-168`（"清理记录"按钮旁加"保护名单"按钮）

**Interfaces:**
- Consumes: Task 2 的四个命令。
- Produces:
  - `type ProtectionRule = { kind: "path" | "category"; value: string; note: string | null; addedAt: number; missing: boolean }`
  - `type ProtectionView = { rules: ProtectionRule[]; categories: { id: string; nameKey: string }[] }`
  - `PROTECTION_CHANGED = "stacker:protection-changed"`
  - `addProtection(kind, value, note?) / removeProtection(kind, value): Promise<ProtectionView>`（成功后 `window.dispatchEvent(new Event(PROTECTION_CHANGED))`）
  - `useProtectionMarks(paths: string[]): { marks: Set<string>; broken: boolean }`
  - `pathsToMarks(paths: string[], flags: boolean[]): Set<string>`（纯函数，供测试）

- [ ] **Step 1: 写失败测试 `protection.test.ts`**

```ts
import { describe, expect, it } from "vitest";
import { pathsToMarks } from "./protection";

describe("pathsToMarks", () => {
  it("keeps the paths whose flag is set", () => {
    expect([...pathsToMarks(["a", "b", "c"], [true, false, true])]).toEqual(["a", "c"]);
  });
  it("treats a short answer as unprotected", () => {
    expect([...pathsToMarks(["a", "b"], [true])]).toEqual(["a"]);
  });
});
```

Run: `npx vitest run src/features/space-analysis/protection.test.ts`
Expected: FAIL（模块不存在）。

- [ ] **Step 2: 实现 `protection.ts`**

```ts
import { useEffect, useState } from "react";
import { invoke } from "../../invoke";

export type ProtectionKind = "path" | "category";
export type ProtectionRule = { kind: ProtectionKind; value: string; note: string | null; addedAt: number; missing: boolean };
export type ProtectionView = { rules: ProtectionRule[]; categories: { id: string; nameKey: string }[] };

/** Fired after the list changes, so every list on the page reads its locks again. */
export const PROTECTION_CHANGED = "stacker:protection-changed";

function changed(view: ProtectionView): ProtectionView {
  window.dispatchEvent(new Event(PROTECTION_CHANGED));
  return view;
}

export const listProtection = () => invoke<ProtectionView>("space_protection_list");
export const addProtection = (kind: ProtectionKind, value: string, note?: string) =>
  invoke<ProtectionView>("space_protection_add", { kind, value, note: note ?? null }).then(changed);
export const removeProtection = (kind: ProtectionKind, value: string) =>
  invoke<ProtectionView>("space_protection_remove", { kind, value }).then(changed);

export function pathsToMarks(paths: string[], flags: boolean[]): Set<string> {
  return new Set(paths.filter((_, i) => flags[i] === true));
}

/** Which of these paths the protection list covers. `broken` means the list could not be read:
 * the page then locks every cleanup rather than offering everything. */
export function useProtectionMarks(paths: string[]): { marks: Set<string>; broken: boolean } {
  const [state, setState] = useState<{ marks: Set<string>; broken: boolean }>({ marks: new Set(), broken: false });
  const [epoch, setEpoch] = useState(0);
  const key = paths.join("\n");
  useEffect(() => {
    const bump = () => setEpoch((n) => n + 1);
    window.addEventListener(PROTECTION_CHANGED, bump);
    return () => window.removeEventListener(PROTECTION_CHANGED, bump);
  }, []);
  useEffect(() => {
    if (!key) { setState({ marks: new Set(), broken: false }); return; }
    let alive = true;
    const list = key.split("\n");
    invoke<boolean[]>("space_protection_marks", { paths: list })
      .then((flags) => { if (alive) setState({ marks: pathsToMarks(list, flags), broken: false }); })
      .catch(() => { if (alive) setState({ marks: new Set(list), broken: true }); });
    return () => { alive = false; };
  }, [key, epoch]);
  return state;
}
```

- [ ] **Step 3: 运行测试**

Run: `npx vitest run src/features/space-analysis/protection.test.ts`
Expected: PASS（2 tests）

- [ ] **Step 4: 实现 `ProtectionModal.tsx`**

```tsx
import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import { useI18n } from "../../../i18n";
import { Modal, operationWasCancelled, useToast } from "../../../ui";
import { KNOWN_ITEM_NAMES } from "../knownNames";
import { addProtection, listProtection, removeProtection, type ProtectionRule, type ProtectionView } from "../protection";

export function ProtectionModal({ onClose }: { onClose: () => void }) {
  const { tr } = useI18n();
  const toast = useToast();
  const [view, setView] = useState<ProtectionView | null>(null);
  const [broken, setBroken] = useState(false);
  const [category, setCategory] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    listProtection().then(setView).catch(() => setBroken(true));
  }, []);

  const categoryName = (id: string) => {
    const key = view?.categories.find((c) => c.id === id)?.nameKey ?? "";
    return tr(KNOWN_ITEM_NAMES[key] ?? id);
  };

  async function run(work: () => Promise<ProtectionView>) {
    setBusy(true);
    try { setView(await work()); } catch { toast(tr("保存保护名单失败，请重试。"), "err"); } finally { setBusy(false); }
  }

  async function addFolder() {
    try {
      const chosen = await open({ directory: true, multiple: false, title: tr("选择要保护的文件夹") });
      if (typeof chosen === "string" && chosen) await run(() => addProtection("path", chosen));
    } catch (error) {
      if (!operationWasCancelled(error)) toast(tr("无法打开目录选择器，请重试。"), "err");
    }
  }

  const label = (rule: ProtectionRule) => rule.kind === "category" ? categoryName(rule.value) : rule.value;
  const taken = new Set(view?.rules.filter((r) => r.kind === "category").map((r) => r.value));

  return <Modal wide title={tr("保护名单")} icon="ti-shield-lock" onClose={busy ? undefined : onClose}
    sub={tr("名单里的文件夹和缓存类别，手动清理和空间不足自动清理都不会删除。")}>
    {broken ? <div className="banner red"><i className="ti ti-alert-triangle lead" /><div className="bt">{tr("保护名单读取失败。修好或删除 space-protection.json 之前，磁盘清理不会删除任何东西。")}</div></div> : <>
      <div className="protection-actions">
        <button className="gh sm" disabled={busy || !view} onClick={addFolder}><i className="ti ti-folder-plus" /> {tr("添加文件夹")}</button>
        <select value={category} disabled={busy || !view} onChange={(e) => setCategory(e.target.value)} aria-label={tr("选择缓存类别")}>
          <option value="">{tr("选择缓存类别…")}</option>
          {view?.categories.filter((c) => !taken.has(c.id)).map((c) => <option key={c.id} value={c.id}>{tr(KNOWN_ITEM_NAMES[c.nameKey] ?? c.id)}</option>)}
        </select>
        <button className="gh sm" disabled={busy || !category} onClick={() => run(() => addProtection("category", category)).then(() => setCategory(""))}>
          <i className="ti ti-plus" /> {tr("添加类别")}
        </button>
      </div>
      {view && view.rules.length === 0 && <div className="space-analysis-empty">{tr("还没有受保护的内容。也可以在清理列表的行上直接点锁形按钮。")}</div>}
      <div className="protection-list">
        {view?.rules.map((rule) => <div className="protection-row" key={`${rule.kind}:${rule.value}`}>
          <i className={`ti ${rule.kind === "category" ? "ti-box" : "ti-folder"}`} />
          <div className="protection-copy">
            <strong title={label(rule)}>{label(rule)}</strong>
            <span>{rule.kind === "category" ? tr("整个缓存类别") : tr("文件夹或文件")}
              {rule.missing && <> · <em className="warn">{tr("路径已不存在")}</em></>}
              {rule.note && <> · {rule.note}</>}
              {rule.addedAt > 0 && <> · {new Date(rule.addedAt * 1000).toLocaleDateString()}</>}
            </span>
          </div>
          <button className="gh sm" disabled={busy} onClick={() => run(() => removeProtection(rule.kind, rule.value))}>{tr("取消保护")}</button>
        </div>)}
      </div>
    </>}
  </Modal>;
}
```

样式：在磁盘清理页使用的样式表中（`grep -rn "space-cleanup-row" src --include=*.css` 找到文件）加：

```css
.protection-actions { display: flex; gap: 8px; align-items: center; margin-bottom: 12px; }
.protection-list { display: flex; flex-direction: column; gap: 6px; max-height: 50vh; overflow: auto; }
.protection-row { display: flex; align-items: center; gap: 10px; padding: 8px 15px; border-radius: 8px; background: var(--bg2); }
.protection-copy { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.protection-copy strong, .protection-copy span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.protection-copy span { font-size: 12px; color: var(--tx2); }
.protection-copy .warn { color: #e4b450; font-style: normal; }
```

（`--bg2` / `--tx2` 以样式表现有变量为准，`grep -n "^\s*--" src/*.css | head` 核对。）

- [ ] **Step 5: 在 ScanLauncher 加按钮**

`ScanLauncher.tsx` 顶部 import `ProtectionModal`；加 `const [protectionOpen, setProtectionOpen] = useState(false);`；在"清理记录"按钮（第 165–168 行）之后加：

```tsx
          <button className="gh" title={tr("设置手动清理和自动清理都不会删除的文件夹和缓存类别")} onClick={() => setProtectionOpen(true)}>
            <i className="ti ti-shield-lock" aria-hidden="true" />
            {tr("保护名单")}
          </button>
```

并在组件返回的 JSX 末尾（`CleanupHistory` 弹窗渲染处旁）加 `{protectionOpen && <ProtectionModal onClose={() => setProtectionOpen(false)} />}`。

- [ ] **Step 6: 检查**

Run: `npm run typecheck`、`npx vitest run src/features/space-analysis`
Expected: 无错误；测试通过。

- [ ] **Step 7: Commit**

```bash
git -C D:/Projects/rust/envswitch add src/features/space-analysis src
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): manage the protection list from the disk cleanup page"
```

---

### Task 8: 列表锁定、行内保护按钮、跳过原因与风险图例

**Files:**
- Modify: `src/features/space-analysis/components/DevelopmentArtifacts.tsx`（`CandidateRows`、`SelectionActions`）
- Modify: `src/pages/Cleanup.tsx`（快速扫描缓存列表）
- Modify: `src/features/space-analysis/components/FileRemoval.tsx`（`useProtectedPaths` 合并用户名单；`REASONS`）
- Modify: `src/features/space-analysis/components/CleanupResultModal.tsx`（原因文案）
- Create: `src/features/space-analysis/components/SafetyLegend.tsx`
- Modify: i18n 英文（`src/en.generated.ts`）

**Interfaces:**
- Consumes: `useProtectionMarks`、`addProtection`、`removeProtection`（Task 7）；原因键 `spaceAnalysis.cleanup.reason.protected`、`userProtected`、`protectionUnreadable`（Task 3/5）

- [ ] **Step 1: `CandidateRows` 锁定受保护行**

在 `CandidateRows` 内：

```tsx
  const { marks, broken } = useProtectionMarks(nodes.map((node) => node.path));
  const isLocked = (node: DirectoryNode) => broken || marks.has(node.path);
  // A protected row that was picked (the safe ones start picked) is dropped from the pick.
  useEffect(() => {
    const locked = nodes.filter((node) => isLocked(node) && cleanup.selected.has(node.nodeId));
    if (locked.length > 0) setCleanupNodesSelected(locked, false);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [marks, broken, nodes]);
```

`useDragPick` 的第一个参数中 `node.safety === "viewOnly" || running` 改为 `node.safety === "viewOnly" || running || isLocked(node)`；行内 `const disabled = ...` 同样加 `|| isLocked(node)`。`space-cleanup-meta` 中安全级别文字之后加：

```tsx
          {isLocked(node) && <span className="bd w"><i className="ti ti-lock" /> {tr("已保护")}</span>}
```

在"问问 AI"按钮之前加保护开关（名单损坏时不显示）：

```tsx
        {!broken && <button type="button" className="space-icon-button"
          title={tr(marks.has(node.path) ? "取消保护" : "保护此项：手动清理和自动清理都不会删除")}
          aria-label={`${tr(marks.has(node.path) ? "取消保护" : "保护此项")}: ${node.name}`}
          onClick={() => void (marks.has(node.path) ? removeProtection("path", node.path) : addProtection("path", node.path)).catch(() => toast(tr("保存保护名单失败，请重试。"), "err"))}>
          <i className={`ti ${marks.has(node.path) ? "ti-lock-open" : "ti-lock"}`} />
        </button>}
```

注意：若名单保护的是某个上级目录，`removeProtection("path", node.path)` 不会解除——此时按钮 title 应提示去名单里取消。处理：`const own = view?.rules...` 太重，改为：取消失败无影响，但点击后若仍受保护，toast `tr("这一项是因为上级文件夹或缓存类别受保护，请在保护名单里取消。")`。实现：`removeProtection` 返回后再调用 `invoke<boolean[]>("space_protection_marks", { paths: [node.path] })`，若 `[true]` 则 toast 上述文字。

`SelectionActions` 里 `selectable` 也要排除受保护项：

```tsx
  const { marks, broken } = useProtectionMarks(nodes.map((node) => node.path));
  const selectable = nodes.filter((node) => canSelectSafety(node.safety) && !broken && !marks.has(node.path));
```

并把"全选"的 `setCleanupNodesSelected(nodes, true)` 改为 `setCleanupNodesSelected(selectable, true)`。

名单损坏时在列表顶部加一行横幅：

```tsx
  {broken && <div className="banner red"><i className="ti ti-alert-triangle lead" /><div className="bt">{tr("保护名单读取失败，清理已全部锁住。请在“保护名单”里查看。")}</div></div>}
```

- [ ] **Step 2: `Cleanup.tsx` 缓存列表**

在组件中 `items` 之后：

```tsx
  const { marks, broken } = useProtectionMarks(items.map((item) => item.path));
  const locked = (item: CacheItem) => broken || marks.has(item.path);
  useEffect(() => {
    setSel((old) => { const next = new Set([...old].filter((path) => !broken && !marks.has(path))); return next.size === old.size ? old : next; });
  }, [marks, broken]);
```

`useDragPick` 第一个参数改为 `item.canSelect && !cleanupBusy && !locked(item) ? [item.path] : []`；`row()` 内勾选框 `disabled` 加 `|| locked(item)`，`checked` 加 `&& !locked(item)`；"清理/智能清理"按钮条件改为 `item.canSelect && !locked(item)`。`categoryBadge(item)` 之后加 `{locked(item) && <span className="bd w"><i className="ti ti-lock" /> {tr("已保护")}</span>}`。

`CacheItem` 加 `id: string`（`toCacheItem` 里 `id: item.id`）。在"打开目录"按钮之前加两个保护按钮（名单损坏时都不显示）：路径保护同 Step 1；类别保护仅当 `item.id` 是可保护类别时显示。可保护类别用 `listProtection()` 在组件挂载时取一次存入 `categoryIds: Set<string>`：

```tsx
  const [categoryIds, setCategoryIds] = useState<Set<string>>(new Set());
  useEffect(() => { listProtection().then((v) => setCategoryIds(new Set(v.categories.map((c) => c.id)))).catch(() => undefined); }, []);
```

```tsx
        {!broken && categoryIds.has(item.id) && !marks.has(item.path) && <button type="button" className="space-icon-button"
          title={tr("保护整个类别：这类缓存在任何位置都不会被清理")} aria-label={`${tr("保护整个类别")}: ${item.name}`}
          onClick={() => void addProtection("category", item.id).catch(() => toast(tr("保存保护名单失败，请重试。"), "err"))}>
          <i className="ti ti-shield-lock" />
        </button>}
```

- [ ] **Step 3: 大文件 / 重复文件 / 项目文件夹**

`FileRemoval.tsx` 的 `useProtectedPaths` 合并用户名单（`DevelopmentProjects`、`DuplicateFiles` 等调用方不用改）：

```ts
export function useProtectedPaths(paths: string[]): Set<string> {
  const [systemProtected, setProtected] = useState<Set<string>>(new Set());
  const user = useProtectionMarks(paths);
  // ...原有 useEffect 不变，只把 setProtected 写入 systemProtected...
  return useMemo(() => new Set([...systemProtected, ...user.marks]), [systemProtected, user.marks]);
}
```

（`user.broken` 时 `useProtectionMarks` 已把全部路径放进 `marks`，等于全部锁住。）`REASONS` 加：

```ts
  userProtected: "在保护名单里，已跳过",
  protectionUnreadable: "保护名单读取失败，没有删除",
```

`LargeFiles.tsx`：`grep -n "useProtectedPaths\|locked" src/features/space-analysis/components/LargeFiles.tsx`；若它没用 `useProtectedPaths`，照 `DuplicateFiles.tsx:104` 的写法加上，并让勾选框 `disabled` 包含 `locked.has(row.path)`。

- [ ] **Step 4: 结果弹窗原因**

`CleanupResultModal.tsx` 的原因表（第 8 行起）加：

```ts
  "spaceAnalysis.cleanup.reason.protected": "在保护名单里，已跳过",
```

结果弹窗里若有按原因汇总的地方，受保护项会以"跳过"计数显示；在汇总区加一行：

```tsx
{protectedCount > 0 && <div className="banner gray"><i className="ti ti-lock lead" /><div className="bt">{protectedCount} {tr("项受保护，已跳过")}</div></div>}
```

其中 `const protectedCount = result.items.filter((i) => i.reasonKey === "spaceAnalysis.cleanup.reason.protected").length;`（变量名以组件内 result 的实际名字为准）。

- [ ] **Step 5: 风险图例 `SafetyLegend.tsx`**

```tsx
import { useI18n } from "../../../i18n";

const LEVELS: [string, string, string][] = [
  ["safe", "安全清理", "纯缓存，删除后会自动重新获取"],
  ["rebuildable", "可重新生成", "依赖或构建产物，下次安装或构建时重新生成，会花些时间"],
  ["needsConfirmation", "需要确认", "删除后可能需要重新下载大量内容或重新配置，请先确认"],
  ["viewOnly", "仅供查看", "只显示占用，Stacker 不会删除"],
];

export function SafetyLegend() {
  const { tr } = useI18n();
  return <div className="space-safety-legend">
    {LEVELS.map(([level, name, meaning]) => <span key={level} title={tr(meaning)}>
      <span className={`space-safety-dot ${level}`} /> {tr(name)}
    </span>)}
  </div>;
}
```

样式（同 Task 7 的样式表）：

```css
.space-safety-legend { display: flex; flex-wrap: wrap; gap: 14px; font-size: 12px; color: var(--tx2); margin: 4px 0 8px; }
.space-safety-legend > span { display: inline-flex; align-items: center; gap: 6px; cursor: help; }
```

在 `Cleanup.tsx` 中 `{safe.length > 0 && <div className="seclabel">...` 之前加 `{view.phase === "completed" && items.length > 0 && <SafetyLegend />}`；在 `AnalysisTabs` 的产物页签（渲染 `CandidateRows` 的地方，`grep -n "CandidateRows" src/features/space-analysis/components/*.tsx`）列表上方也加 `<SafetyLegend />`。

- [ ] **Step 6: 英文文案**

Run: `npm run check:i18n`
Expected: 列出本任务和 Task 7 新增的中文串缺英文。按 `src/en.generated.ts` 现有格式逐条补上英文（例："保护名单": "Protection list"，"已保护": "Protected"，"取消保护": "Unprotect"，"在保护名单里，已跳过": "On the protection list, skipped"），再运行直到通过。`watch.rs` 里的两句运行记录说明若页面经 `tr` 显示，也一并补上（"{n} 项在保护名单里，已跳过" 是拼接串，页面若按整句翻译则改为把数字放在句首并在前端匹配；先 `grep -n "notes" src/features/space-analysis/components/LowSpaceAuto.tsx` 看 notes 怎么显示，再决定）。

- [ ] **Step 7: 全量检查**

Run: `npm run typecheck`、`npm run test`、`npm run lint`
Expected: 全部通过。

- [ ] **Step 8: Commit**

```bash
git -C D:/Projects/rust/envswitch add src
git -C D:/Projects/rust/envswitch commit -m "feat(cleanup): lock protected rows, protect from the row, explain the safety levels"
```

---

### Task 9: 端到端验证

不改代码，只验证。

- [ ] **Step 1:** `cargo test --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib` 全部通过；`cargo clippy --manifest-path D:/Projects/rust/envswitch/src-tauri/Cargo.toml --lib -- -D warnings` 无警告。
- [ ] **Step 2:** 用终端标签（`run_in_terminal`）启动 `npm run tauri dev`，在开发窗口中：
  1. 打开"保护名单"，添加一个测试文件夹（在 scratchpad 里建一个带 `Cargo.toml` 和 `target` 的假项目）与类别 "npm"。
  2. 深度扫描该测试目录：`target` 行显示"已保护"、勾选框禁用。
  3. 快速扫描：npm 缓存行显示"已保护"。
  4. 先扫描、后在名单里加保护、再点清理：结果弹窗显示"1 项受保护，已跳过"，`target` 仍在。
  5. 把 `%APPDATA%\stacker\space-protection.json` 改成坏的 JSON：页面横幅出现、所有清理锁住；恢复后解锁。
  6. 测试结束删除测试文件夹，并把名单恢复为测试前的内容（若测试前没有该文件则删除它）。
- [ ] **Step 3:** 预演 `live_low_space_plan`（见 Task 6 Step 4），逐条读路径。
- [ ] **Step 4:** 截图交给用户验收。

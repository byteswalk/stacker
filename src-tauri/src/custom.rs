//! 自定义私有源：用户自建镜像（可含鉴权），密码用 DPAPI 加密落盘。
//! 自定义源会合并进对应工具的镜像列表（merge_into），detect/apply/方案/代理白名单
//! 全部自动复用内置换源逻辑；apply 时若带凭据，再为 npm/pip 注入鉴权。
//! 存储 %APPDATA%\stacker\custom_sources.json

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::{backup, dpapi, sources, winenv};

#[derive(Serialize, Deserialize, Clone)]
struct CustomSource {
    id: String,   // "custom:<毫秒时间戳>"
    tool: String, // 内置工具 id（pip/npm/go/...）
    name: String,
    url: String,
    username: String, // 可空
    #[serde(default)]
    enc_password: Vec<u8>, // DPAPI 密文，空=无密码
}

/// 给前端的 DTO（不含密文，只标注是否有密码）；也用作导出/导入格式。
#[derive(Serialize, Deserialize, Clone)]
pub struct CustomDTO {
    pub id: String,
    pub tool: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub has_password: bool,
}

fn store_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("stacker")
        .join("custom_sources.json")
}

fn load() -> Vec<CustomSource> {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_all(list: &[CustomSource]) -> Result<(), String> {
    let p = store_path();
    if let Some(par) = p.parent() {
        std::fs::create_dir_all(par).map_err(|e| e.to_string())?;
    }
    let s = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(&p, s).map_err(|e| e.to_string())
}

fn host_of(url: &str) -> String {
    let after = url.split("://").nth(1).unwrap_or(url);
    let host = after.split('/').next().unwrap_or("");
    host.split('@').next_back().unwrap_or(host).to_string()
}

/// 把自定义源作为镜像合并进对应工具（供 sources::tools() 调用）。
pub fn merge_into(tools: &mut [sources::Tool]) {
    for c in load() {
        if let Some(t) = tools.iter_mut().find(|t| t.id == c.tool) {
            t.mirrors.push(sources::Mirror {
                id: c.id.clone(),
                name: format!("{}（自定义）", c.name),
                url: c.url.clone(),
                host: host_of(&c.url),
            });
        }
    }
}

// ── DTO 转换 ──
fn dto(c: &CustomSource) -> CustomDTO {
    CustomDTO {
        id: c.id.clone(),
        tool: c.tool.clone(),
        name: c.name.clone(),
        url: c.url.clone(),
        username: c.username.clone(),
        has_password: !c.enc_password.is_empty(),
    }
}

#[tauri::command]
pub fn custom_list() -> Vec<CustomDTO> {
    load().iter().map(dto).collect()
}

fn has_crlf(s: &str) -> bool {
    s.contains('\r') || s.contains('\n')
}

fn validate_custom_fields(
    tool: &str,
    name: &str,
    url: &str,
    username: &str,
    password: Option<&str>,
) -> Result<(), String> {
    let name = name.trim();
    let url = url.trim();
    if name.is_empty() {
        return Err("名称不能为空".into());
    }
    if has_crlf(name) || has_crlf(url) || has_crlf(username) || password.is_some_and(has_crlf) {
        return Err("配置字段不能包含换行符".into());
    }
    if !url.starts_with("http://")
        && !url.starts_with("https://")
        && !url.starts_with("sparse+http://")
        && !url.starts_with("sparse+https://")
    {
        return Err("地址需以 http(s):// 开头".into());
    }
    if !sources::tools_builtin_ids().contains(&tool) {
        return Err(format!("未知工具：{tool}"));
    }
    Ok(())
}

/// 新建/编辑自定义源。
/// - id 为空 => 新建；非空 => 按 id 覆盖。
/// - password: None=不动原密码；Some("")=清除；Some(x)=设置（DPAPI 加密）。
#[tauri::command]
pub fn custom_save(
    id: Option<String>,
    tool: String,
    name: String,
    url: String,
    username: String,
    password: Option<String>,
) -> Result<CustomDTO, String> {
    validate_custom_fields(&tool, &name, &url, &username, password.as_deref())?;
    let name = name.trim().to_string();
    let url = url.trim().to_string();

    let mut list = load();
    let editing_id = id.filter(|s| !s.is_empty());

    // 计算密文：编辑时 None 表示沿用原密文
    let prev_enc = editing_id
        .as_ref()
        .and_then(|eid| list.iter().find(|c| &c.id == eid))
        .map(|c| c.enc_password.clone())
        .unwrap_or_default();
    let enc_password = match password {
        None => prev_enc,
        Some(p) if p.is_empty() => Vec::new(),
        Some(p) => dpapi::encrypt(&p)?,
    };

    let rec = CustomSource {
        id: editing_id
            .clone()
            .unwrap_or_else(|| format!("custom:{}", chrono::Local::now().timestamp_millis())),
        tool,
        name,
        url,
        username: username.trim().to_string(),
        enc_password,
    };

    match editing_id {
        Some(eid) => {
            let slot = list.iter_mut().find(|c| c.id == eid).ok_or("源不存在")?;
            *slot = rec.clone();
        }
        None => list.push(rec.clone()),
    }
    save_all(&list)?;
    Ok(dto(&rec))
}

#[tauri::command]
pub fn custom_delete(id: String) -> Result<(), String> {
    let mut list = load();
    let before = list.len();
    list.retain(|c| c.id != id);
    if list.len() == before {
        return Err("源不存在".into());
    }
    save_all(&list)
}

/// 导出自定义源定义（不含密码——DPAPI 密文跨机无意义）。
pub fn export_all() -> Vec<CustomDTO> {
    load().iter().map(dto).collect()
}

/// 导入自定义源（按 id 或同名去重）。密码需在新机重新填写。返回写入数。
pub fn import_merge(incoming: Vec<CustomDTO>) -> Result<usize, String> {
    for it in &incoming {
        validate_custom_fields(&it.tool, &it.name, &it.url, &it.username, None)?;
    }
    let mut list = load();
    let mut n = 0;
    for it in incoming {
        let name = it.name.trim().to_string();
        let url = it.url.trim().to_string();
        list.retain(|c| c.id != it.id && c.name != name);
        list.push(CustomSource {
            id: if it.id.is_empty() {
                format!(
                    "custom:{}",
                    chrono::Local::now().timestamp_millis() + n as i64
                )
            } else {
                it.id
            },
            tool: it.tool,
            name,
            url,
            username: it.username.trim().to_string(),
            enc_password: Vec::new(),
        });
        n += 1;
    }
    save_all(&list)?;
    Ok(n)
}

#[derive(Serialize)]
pub struct CustomImportSummary {
    pub added: usize,
    pub skipped: usize,
}

/// 导入本地自定义源，但不覆盖用户已有记录。按 id / 名称 / 工具+地址判重。
pub fn import_preserve(incoming: Vec<CustomDTO>) -> Result<CustomImportSummary, String> {
    let mut list = load();
    let mut added = 0usize;
    let mut skipped = 0usize;
    for it in incoming {
        if validate_custom_fields(&it.tool, &it.name, &it.url, &it.username, None).is_err() {
            skipped += 1;
            continue;
        }
        let url = it.url.trim().to_string();
        let name = it.name.trim().to_string();
        let exists = list.iter().any(|c| {
            (!it.id.is_empty() && c.id == it.id)
                || c.name == name
                || (c.tool == it.tool && c.url.trim_end_matches('/') == url.trim_end_matches('/'))
        });
        if exists {
            skipped += 1;
            continue;
        }
        list.push(CustomSource {
            id: if it.id.is_empty() {
                format!(
                    "custom:{}",
                    chrono::Local::now().timestamp_millis() + added as i64
                )
            } else {
                it.id
            },
            tool: it.tool,
            name,
            url,
            username: it.username.trim().to_string(),
            enc_password: Vec::new(),
        });
        added += 1;
    }
    save_all(&list)?;
    Ok(CustomImportSummary { added, skipped })
}

// ── 鉴权注入（apply_source 在写完 URL 后调用）──

fn b64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn npmrc_set(key: &str, value: &str) -> Result<(), String> {
    if has_crlf(key) || has_crlf(value) {
        return Err("npmrc 凭据字段不能包含换行符".into());
    }
    let p = sources::npmrc_path();
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut out = String::new();
    let mut done = false;
    for line in text.lines() {
        if line.trim_start().starts_with(&format!("{key}=")) {
            out.push_str(&format!("{key}={value}\n"));
            done = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&format!("{key}={value}\n"));
    }
    std::fs::write(&p, out).map_err(|e| e.to_string())
}

/// 把 user:pass 凭据嵌进 URL 的 scheme 之后（用于 pip / go）。用户名和密码各自百分号编码：
/// 密码里的 `@ : /` 不编码会把 URL 拆错。
fn embed_creds(url: &str, username: &str, password: &str) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    if username.is_empty() && password.is_empty() {
        return url.to_string();
    }
    let encode = |part: &str| utf8_percent_encode(part, NON_ALPHANUMERIC).to_string();
    let creds = if username.is_empty() {
        encode(password)
    } else {
        format!("{}:{}", encode(username), encode(password))
    };
    for scheme in ["sparse+https://", "sparse+http://", "https://", "http://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            return format!("{scheme}{creds}@{rest}");
        }
    }
    url.to_string()
}

fn groovy_esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}
fn toml_esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

/// `credentials.toml` with Stacker's `[registries.stacker]` table replaced (or added) and
/// every other table kept as written.
fn upsert_stacker_credentials(existing: Option<&str>, token: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in existing.unwrap_or("").lines() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.starts_with('[') {
            // A header may carry a trailing comment: `[registries.stacker] # note`.
            let header = trimmed.split('#').next().unwrap_or("").trim();
            let header = header
                .trim_start_matches('[')
                .trim_end_matches(']')
                .replace([' ', '"', '\''], "");
            skipping = header == "registries.stacker";
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!(
        "[registries.stacker]\ntoken = \"{}\"\n",
        toml_esc(token)
    ));
    out
}

/// 写入含凭据的配置文件。备份由调用方负责（多数文件已在 sources::apply 阶段备份）。
fn write_file_secret(p: &std::path::Path, content: &str) -> Result<(), String> {
    if let Some(par) = p.parent() {
        std::fs::create_dir_all(par).map_err(|e| e.to_string())?;
    }
    std::fs::write(p, content).map_err(|e| e.to_string())
}

fn render_gradle_init_with_auth(
    existing: Option<&str>,
    url: &str,
    username: &str,
    password: &str,
) -> String {
    let mut prefix = String::new();
    if let Some(text) = existing {
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("System.setProperty('http.")
                || trimmed.starts_with("System.setProperty('https.")
            {
                prefix.push_str(line);
                prefix.push('\n');
            }
        }
        if !prefix.is_empty() {
            prefix.push('\n');
        }
    }
    format!(
        "{prefix}def stackerRepoUrls = ['{url}']\n\
def stackerRepoUser = '{u}'\n\
def stackerRepoPassword = '{p}'\n\
def stackerApplyRepos = {{ settings, repositories, includePluginPortal ->\n\
    repositories.clear()\n\
    stackerRepoUrls.each {{ repoUrl ->\n\
        repositories.maven {{\n\
            url = settings.uri(repoUrl)\n\
            credentials {{\n\
                username = stackerRepoUser\n\
                password = stackerRepoPassword\n\
            }}\n\
        }}\n\
    }}\n\
    repositories.google()\n\
    repositories.mavenCentral()\n\
    if (includePluginPortal) {{ repositories.gradlePluginPortal() }}\n\
}}\n\
def stackerSettingsReposApplied = false\n\
settingsEvaluated {{ settings ->\n\
    try {{\n\
        settings.pluginManagement {{ repositories {{ stackerApplyRepos(settings, delegate, true) }} }}\n\
    }} catch (Throwable ignored) {{}}\n\
    try {{\n\
        settings.dependencyResolutionManagement {{ repositories {{ stackerApplyRepos(settings, delegate, false) }} }}\n\
        stackerSettingsReposApplied = true\n\
    }} catch (Throwable ignored) {{}}\n\
}}\n\
gradle.projectsLoaded {{ gradle ->\n\
    if (!stackerSettingsReposApplied) {{\n\
        gradle.rootProject.allprojects {{ project ->\n\
            project.repositories.clear()\n\
            stackerRepoUrls.each {{ repoUrl ->\n\
                project.repositories.maven {{\n\
                    url = project.uri(repoUrl)\n\
                    credentials {{\n\
                        username = stackerRepoUser\n\
                        password = stackerRepoPassword\n\
                    }}\n\
                }}\n\
            }}\n\
            project.repositories.google()\n\
            project.repositories.mavenCentral()\n\
        }}\n\
    }}\n\
}}\n",
        url = groovy_esc(url),
        u = groovy_esc(username),
        p = groovy_esc(password)
    )
}

/// 若该自定义源带凭据，按 handler 注入鉴权。无凭据则不动。
/// npm/yarn=_authToken|_auth、pip/go=URL 内嵌、maven=settings.xml<server>、
/// gradle=init.gradle credentials{}、cargo=registries+credentials.toml。
pub fn apply_auth(handler: &str, mirror: &sources::Mirror) -> Result<(), String> {
    let list = load();
    let Some(c) = list.iter().find(|c| c.id == mirror.id) else {
        return Ok(());
    };
    if c.enc_password.is_empty() && c.username.is_empty() {
        return Ok(());
    }
    let pass = if c.enc_password.is_empty() {
        String::new()
    } else {
        dpapi::decrypt(&c.enc_password)?
    };
    if has_crlf(&c.url) || has_crlf(&c.username) || has_crlf(&pass) {
        return Err("自定义源凭据包含非法换行符".into());
    }
    let host = host_of(&c.url);

    match handler {
        "npmrc" | "yarnrc" => {
            // npmrc 换源时 sources::apply 已备份过 .npmrc；yarnrc 换源只备份了 .yarnrc，
            // 这里写的却是 .npmrc，所以先备份一次。
            if handler == "yarnrc" {
                backup::backup_file(&sources::npmrc_path());
            }
            if c.username.is_empty() {
                // 仅密码 => 当作 token
                if !pass.is_empty() {
                    npmrc_set(&format!("//{host}/:_authToken"), &pass)?;
                }
            } else {
                // 用户名+密码 => Basic
                let auth = b64(format!("{}:{}", c.username, pass).as_bytes());
                npmrc_set(&format!("//{host}/:_auth"), &auth)?;
                npmrc_set("always-auth", "true")?;
            }
            Ok(())
        }
        "go_env" => {
            // 凭据嵌进 GOPROXY（Go 支持 https://user:pass@host）
            backup::backup_env(winenv::Hive::User, "go-source", &["GOPROXY"]);
            winenv::set_user("GOPROXY", &embed_creds(&c.url, &c.username, &pass))
        }
        "maven_settings" => {
            // 原地合并 settings.xml，保留 proxies / localRepository / profiles 与其他 servers
            let path = sources::maven_path();
            let existing = std::fs::read_to_string(&path).ok();
            let xml = sources::upsert_maven_server(existing.as_deref(), &c.url, &c.username, &pass);
            write_file_secret(&path, &xml)
        }
        "gradle_init" => {
            // 保留 init.gradle 中已写入的代理 System.setProperty 行
            let path = sources::gradle_path();
            let existing = std::fs::read_to_string(&path).ok();
            let g = render_gradle_init_with_auth(existing.as_deref(), &c.url, &c.username, &pass);
            write_file_secret(&path, &g)
        }
        "cargo_config" => {
            // config.toml 用具名 registry + 源替换；token 写 credentials.toml（不落明文备份）
            let cfg = format!(
"[registries.stacker]\nindex = \"{idx}\"\n\n[source.crates-io]\nreplace-with = \"stacker\"\n\n[source.stacker]\nregistry = \"{idx}\"\n",
                idx = toml_esc(&c.url));
            let cargo_cfg = sources::cargo_path();
            write_file_secret(&cargo_cfg, &cfg)?;
            let token = if pass.is_empty() {
                c.username.clone()
            } else {
                pass.clone()
            };
            if !token.is_empty() {
                let cred = cargo_cfg
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .join("credentials.toml");
                // 备份后合并：只替换 [registries.stacker]，保留其他 registry 的 token。
                backup::backup_file(&cred);
                let existing = std::fs::read_to_string(&cred).ok();
                write_file_secret(
                    &cred,
                    &upsert_stacker_credentials(existing.as_deref(), &token),
                )?;
            }
            Ok(())
        }
        "pip_ini" => {
            // 把凭据百分号编码后嵌进 index-url
            let withc = embed_creds(&c.url, &c.username, &pass);
            let p = sources::pip_path();
            let mut conf = ini::Ini::load_from_file(&p).unwrap_or_else(|_| ini::Ini::new());
            conf.with_section(Some("global"))
                .set("index-url", withc.as_str());
            if !host.is_empty() {
                conf.with_section(Some("install"))
                    .set("trusted-host", host.as_str());
            }
            conf.write_to_file(&p).map_err(|e| e.to_string())
        }
        // go/cargo/maven/gradle 私有源的鉴权格式各异，暂仅 URL（待确认后再接）
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_encoded_into_the_url() {
        assert_eq!(
            embed_creds("https://proxy.example/go", "me@corp", "p@ss:w/rd"),
            "https://me%40corp:p%40ss%3Aw%2Frd@proxy.example/go"
        );
        assert_eq!(
            embed_creds("https://proxy.example", "", ""),
            "https://proxy.example"
        );
    }

    #[test]
    fn custom_validation_and_import_merge_reject_invalid_tool_scheme_and_newlines() {
        assert!(
            validate_custom_fields("unknown_tool", "n", "https://a.example", "", None).is_err()
        );
        assert!(validate_custom_fields("pip", "n", "file:///etc/passwd", "", None).is_err());
        assert!(
            validate_custom_fields("cargo", "n", "sparse+file:///etc/passwd", "", None).is_err()
        );
        assert!(
            validate_custom_fields("cargo", "n", "sparse+https://index.example/", "", None).is_ok()
        );
        assert!(validate_custom_fields("pip", "n", "https://a.example", "u\ninj", None).is_err());
        assert!(
            validate_custom_fields("pip", "n", "https://a.example", "u", Some("p\r\ninj")).is_err()
        );
        assert!(validate_custom_fields("pip", "n", "https://a.example", "u", Some("p")).is_ok());

        let bad_tool = vec![CustomDTO {
            id: "custom:1".into(),
            tool: "bogus".into(),
            name: "x".into(),
            url: "https://a.example".into(),
            username: String::new(),
            has_password: false,
        }];
        assert!(import_merge(bad_tool).is_err());

        let bad_scheme = vec![CustomDTO {
            id: "custom:2".into(),
            tool: "pip".into(),
            name: "x".into(),
            url: "javascript:alert(1)".into(),
            username: String::new(),
            has_password: false,
        }];
        assert!(import_merge(bad_scheme).is_err());
    }

    #[test]
    fn maven_and_gradle_auth_preserve_existing_proxy_and_local_repo() {
        let existing_maven = "<settings>\n  <localRepository>D:\\m2\\repo</localRepository>\n  <proxies>\n    <proxy>\n      <id>stacker-http</id>\n      <active>true</active>\n      <protocol>http</protocol>\n      <host>127.0.0.1</host>\n      <port>7890</port>\n    </proxy>\n  </proxies>\n</settings>\n";
        let merged_maven = sources::upsert_maven_server(
            Some(existing_maven),
            "https://corp.example/maven",
            "alice",
            "s3<ret&pass",
        );
        assert!(merged_maven.contains("<localRepository>D:\\m2\\repo</localRepository>"));
        assert!(merged_maven.contains("<id>stacker-http</id>"));
        assert!(merged_maven.contains("<username>alice</username>"));
        assert!(merged_maven.contains("<password>s3&lt;ret&amp;pass</password>"));
        assert!(merged_maven.contains("https://corp.example/maven"));

        let existing_gradle = "System.setProperty('http.proxyHost', '127.0.0.1')\nSystem.setProperty('http.proxyPort', '7890')\n\nallprojects {}\n";
        let merged_gradle = render_gradle_init_with_auth(
            Some(existing_gradle),
            "https://corp.example/gradle",
            "alice",
            "p'w",
        );
        assert!(merged_gradle.contains("System.setProperty('http.proxyHost', '127.0.0.1')"));
        assert!(merged_gradle.contains("System.setProperty('http.proxyPort', '7890')"));
        assert!(merged_gradle.contains("def stackerRepoPassword = 'p\\'w'"));
    }

    #[test]
    fn cargo_credentials_merge_keeps_other_registries() {
        let existing = "[registry]\ntoken = \"crates-io-token\"\n\n[registries.stacker]\ntoken = \"old\"\n\n[registries.corp]\ntoken = \"corp-token\"\n";
        let merged = upsert_stacker_credentials(Some(existing), "new\"tok");
        assert!(merged.contains("[registry]\ntoken = \"crates-io-token\""));
        assert!(merged.contains("[registries.corp]\ntoken = \"corp-token\""));
        assert!(merged.contains("[registries.stacker]\ntoken = \"new\\\"tok\""));
        assert!(!merged.contains("\"old\""));
        assert_eq!(merged.matches("[registries.stacker]").count(), 1);
        assert_eq!(
            upsert_stacker_credentials(None, "t"),
            "[registries.stacker]\ntoken = \"t\"\n"
        );
    }

    #[test]
    fn cargo_credentials_merge_sees_commented_header_and_bom() {
        let existing = "\u{feff}[registries.stacker] # mine\ntoken = \"old\"\n[registries.corp]\ntoken = \"c\"\n";
        let merged = upsert_stacker_credentials(Some(existing), "new");
        assert!(!merged.contains("\"old\""));
        assert_eq!(merged.matches("[registries.stacker]").count(), 1);
        assert!(merged.contains("[registries.corp]\ntoken = \"c\""));
    }
}

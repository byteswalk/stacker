//! 下载器：从 URL 下载 zip（带进度事件 install-progress）→ 解压到目标目录。
//! 给手动生态（JDK / Maven / Gradle / Go）"无管理器自带下载"用。strip_top 去掉压缩包顶层目录。

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::Emitter;

// 下载/安装的取消标志（下载循环 + run_with_heartbeat 检查；前端取消按钮调 op_cancel）。
static OP_CANCEL: AtomicBool = AtomicBool::new(false);
const DOWNLOAD_STALL_TIMEOUT_SECS: u64 = 30;
const PROCESS_LONG_HINT_SECS: u64 = 180;
const DOWNLOAD_ATTEMPTS_PER_SOURCE: usize = 2;

/// Waits until no other program holds a file Stacker just downloaded. A virus scanner reads a
/// new installer for seconds after it lands, and an installer, msiexec or a signature check
/// started meanwhile cannot open it and fails with a misleading error. `waiting` is called
/// once, the first time the file turns out to be held.
pub(crate) fn wait_until_free(
    path: &Path,
    limit: Duration,
    waiting: impl FnOnce(),
) -> Result<(), String> {
    let started = Instant::now();
    let mut waiting = Some(waiting);
    loop {
        match open_exclusive(path) {
            Ok(()) => return Ok(()),
            Err(error) if is_sharing_violation(&error) => {
                if let Some(say) = waiting.take() {
                    say();
                }
                if started.elapsed() >= limit {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    return Err(format!(
                        "{name} 一直被其他程序占用（常见于安全软件正在检查刚下载的文件），请稍后重试"
                    ));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(error) => return Err(format!("无法打开 {}：{error}", path.display())),
        }
    }
}

#[cfg(windows)]
fn open_exclusive(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .map(drop)
}

#[cfg(not(windows))]
fn open_exclusive(path: &Path) -> std::io::Result<()> {
    fs::File::open(path).map(drop)
}

/// ERROR_SHARING_VIOLATION or ERROR_LOCK_VIOLATION: someone else has the file open.
fn is_sharing_violation(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(32 | 33))
}

/// An installer's own log as text. msiexec writes UTF-16 with a byte-order mark; read as UTF-8
/// that comes out empty, and the one place saying why an install failed is lost.
pub(crate) fn read_installer_log(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| {
                if le {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes.as_slice() {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        other => String::from_utf8_lossy(other).into_owned(),
    }
}

/// What a Windows Installer log says went wrong: its numbered error, else the action that
/// returned failure. `None` when the log says nothing of either.
pub(crate) fn msi_failure_reason(log: &str) -> Option<String> {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    // "Error 1310. ..." / "错误 1310。..." carries the reason in words.
    let numbered = lines.iter().find(|line| {
        let rest = line
            .strip_prefix("Error ")
            .or_else(|| line.strip_prefix("错误 "))
            .unwrap_or("");
        rest.len() > 4 && rest.as_bytes()[..4].iter().all(u8::is_ascii_digit)
    });
    if let Some(line) = numbered {
        return Some(line.chars().take(300).collect());
    }
    // Otherwise the action that failed: "Action ended ...: InstallFiles. Return value 3."
    lines
        .iter()
        .find(|line| line.contains("Return value 3"))
        .map(|line| line.chars().take(300).collect())
}

pub(crate) fn diagnostic_excerpt(text: &str) -> String {
    const MAX_CHARS: usize = 128 * 1024;
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_CHARS {
        return trimmed.to_string();
    }

    let tail = trimmed
        .chars()
        .rev()
        .take(MAX_CHARS)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    format!("[installer output truncated; showing the final {MAX_CHARS} characters]\n{tail}")
}

fn process_log_line(msg: impl AsRef<str>) {
    log::debug!(target: "stacker::installer", "{}", msg.as_ref());
}
/// Cancel flag and log sink of a background agent task running on the current thread.
#[derive(Clone)]
pub struct TaskContext {
    pub cancel: std::sync::Arc<AtomicBool>,
    pub log: std::sync::Arc<dyn Fn(&str) + Send + Sync>,
}

thread_local! {
    static TASK_CONTEXT: std::cell::RefCell<Option<TaskContext>> = const { std::cell::RefCell::new(None) };
}

/// Runs `work` with a task-scoped cancel flag and log sink. Installer helpers called inside
/// it report to this task instead of the single global operation.
pub fn with_task_context<R>(context: TaskContext, work: impl FnOnce() -> R) -> R {
    struct Restore(Option<TaskContext>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            TASK_CONTEXT.with(|slot| *slot.borrow_mut() = previous);
        }
    }
    let previous = TASK_CONTEXT.with(|slot| slot.borrow_mut().replace(context));
    let _restore = Restore(previous);
    work()
}

pub fn current_task_context() -> Option<TaskContext> {
    TASK_CONTEXT.with(|slot| slot.borrow().clone())
}

/// Sends a progress line to the current task; returns false outside a task.
pub fn task_log(line: &str) -> bool {
    match current_task_context() {
        Some(context) => {
            (context.log)(line);
            true
        }
        None => false,
    }
}

pub fn op_reset() {
    if current_task_context().is_none() {
        OP_CANCEL.store(false, Ordering::SeqCst);
    }
}
pub fn op_cancelled() -> bool {
    match current_task_context() {
        Some(context) => context.cancel.load(Ordering::SeqCst),
        None => OP_CANCEL.load(Ordering::SeqCst),
    }
}

/// 取消当前下载 / 安装。
#[tauri::command]
pub fn op_cancel() {
    OP_CANCEL.store(true, Ordering::SeqCst);
}

fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("taskkill");
        c.args(["/PID", &child.id().to_string(), "/T", "/F"]);
        c.creation_flags(0x08000000);
        let _ = c.output();
    }
    let _ = child.kill();
}

pub(crate) fn extract_zip(zip_path: &Path, dest: &Path, strip_top: bool) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut ar = zip::ZipArchive::new(file).map_err(|e| format!("打开压缩包失败：{e}"))?;
    // 顶层公共目录（如 jdk-21.0.5+11/），strip 后直接落到 dest
    let prefix = if strip_top && !ar.is_empty() {
        let n = ar
            .by_index(0)
            .map_err(|e| e.to_string())?
            .name()
            .map_err(|e| e.to_string())?
            .to_string();
        n.find('/').map(|i| n[..=i].to_string()).unwrap_or_default()
    } else {
        String::new()
    };
    fs::create_dir_all(dest).ok();
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if name.contains("..") {
            continue;
        } // 防 zip-slip
        let rel = if !prefix.is_empty() && name.starts_with(&prefix) {
            name[prefix.len()..].to_string()
        } else {
            name.clone()
        };
        if rel.is_empty() {
            continue;
        }
        let Some(safe_rel) = safe_zip_rel(&rel) else {
            continue;
        };
        let outpath = dest.join(safe_rel);
        if f.is_dir() || rel.ends_with('/') {
            fs::create_dir_all(&outpath).ok();
            continue;
        }
        if let Some(p) = outpath.parent() {
            fs::create_dir_all(p).ok();
        }
        let mut out = fs::File::create(&outpath).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn safe_zip_rel(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(part) => {
                if part.to_string_lossy().contains(':') {
                    return None;
                }
                out.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn executable_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

/// Where installed tools and runtimes live, for every build. A portable build used to keep them
/// beside its own executable, which every upgrade (a new folder) left behind and removing an
/// old version's folder deleted; `tool_relocation` moves what is still there.
fn managed_storage_root_for(local_data_dir: Option<PathBuf>) -> PathBuf {
    local_data_dir
        .unwrap_or_else(std::env::temp_dir)
        .join("Stacker")
}

pub fn managed_storage_root() -> PathBuf {
    managed_storage_root_for(dirs::data_local_dir())
}

pub fn managed_tools_root() -> PathBuf {
    managed_storage_root().join("tools")
}

pub fn managed_runtimes_root() -> PathBuf {
    managed_storage_root().join("runtimes")
}

/// Stacker 所在目录。只用于打开终端和兼容旧版本，不再作为工具安装目录。
#[tauri::command]
pub fn app_dir() -> String {
    executable_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Stacker 管理的运行时默认目录：安装版和免安装版都使用本地应用数据目录。
#[tauri::command]
pub fn managed_runtime_dir() -> Result<String, String> {
    let root = managed_runtimes_root();
    std::fs::create_dir_all(&root).map_err(|error| format!("无法创建运行时目录：{error}"))?;
    Ok(root.to_string_lossy().into_owned())
}

/// 跑一个长命令：流式发真实输出进度（按 \r/\n 切分）+ 心跳兜底 + 可取消（杀子进程）。
/// 进度走 "install-progress"；stderr 收集，失败时返回末行。
pub fn run_with_heartbeat(
    window: &tauri::Window,
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    label: &str,
) -> Result<(), String> {
    run_with_heartbeat_impl(window, program, args, envs, label, None)
}

pub fn run_with_heartbeat_until(
    window: &tauri::Window,
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    label: &str,
    success_probe: &dyn Fn() -> bool,
) -> Result<(), String> {
    run_with_heartbeat_impl(window, program, args, envs, label, Some(success_probe))
}

fn run_with_heartbeat_impl(
    window: &tauri::Window,
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    label: &str,
    success_probe: Option<&dyn Fn() -> bool>,
) -> Result<(), String> {
    use std::io::Read;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    op_reset();
    process_log_line(format!(
        "process start program={} args={:?} envs={:?} label={label}",
        program, args, envs
    ));
    let mut c = std::process::Command::new(program);
    c.args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in envs {
        c.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    let mut child = c.spawn().map_err(|e| {
        log::error!(
            target: "stacker::installer",
            "process spawn failed: program={program} label={label} error={e}"
        );
        format!("启动失败：{e}")
    })?;

    // stdout 线程：按 \r/\n 切分，逐段当进度发（捕获 \r 刷新的下载条）
    let mut out = child.stdout.take().unwrap();
    let win = window.clone();
    let t_out = std::thread::spawn(move || {
        let mut line: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 512];
        while let Ok(n) = out.read(&mut chunk) {
            if n == 0 {
                break;
            }
            for &b in &chunk[..n] {
                if b == b'\r' || b == b'\n' {
                    if !line.is_empty() {
                        let l = String::from_utf8_lossy(&line).trim().to_string();
                        if !l.is_empty() {
                            let _ = win.emit("install-progress", l.clone());
                            process_log_line(format!("stdout {l}"));
                        }
                        line.clear();
                    }
                } else {
                    line.push(b);
                }
            }
        }
    });
    // stderr 线程：收集（失败时取末行），同时把 rustup/安装器常见的 stderr 进度实时发给前端。
    let mut err = child.stderr.take().unwrap();
    let buf = Arc::new(Mutex::new(String::new()));
    let b2 = buf.clone();
    let win_err = window.clone();
    let t_err = std::thread::spawn(move || {
        let mut line: Vec<u8> = Vec::new();
        let mut all: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 512];
        while let Ok(n) = err.read(&mut chunk) {
            if n == 0 {
                break;
            }
            all.extend_from_slice(&chunk[..n]);
            for &b in &chunk[..n] {
                if b == b'\r' || b == b'\n' {
                    if !line.is_empty() {
                        let l = String::from_utf8_lossy(&line).trim().to_string();
                        if !l.is_empty() {
                            let _ = win_err.emit("install-progress", l.clone());
                            process_log_line(format!("stderr {l}"));
                        }
                        line.clear();
                    }
                } else {
                    line.push(b);
                }
            }
        }
        if !line.is_empty() {
            let l = String::from_utf8_lossy(&line).trim().to_string();
            if !l.is_empty() {
                let _ = win_err.emit("install-progress", l.clone());
                process_log_line(format!("stderr {l}"));
            }
        }
        *b2.lock().unwrap() = String::from_utf8_lossy(&all).into_owned();
    });

    let start = Instant::now();
    let mut ready_since: Option<Instant> = None;
    let status = loop {
        if op_cancelled() {
            process_log_line("process cancelled by user");
            kill_process_tree(&mut child);
            let _ = child.wait();
            let _ = t_out.join();
            let _ = t_err.join();
            return Err("已取消".into());
        }
        if let Some(probe) = success_probe {
            if probe() {
                let ready_at = *ready_since.get_or_insert_with(Instant::now);
                let _ = window.emit(
                    "install-progress",
                    format!("{label} · 已检测到版本文件就绪，正在等待安装器收尾…"),
                );
                if ready_at.elapsed() > Duration::from_secs(8) {
                    kill_process_tree(&mut child);
                    let _ = child.wait();
                    let _ = t_out.join();
                    let _ = t_err.join();
                    return Ok(());
                }
            } else {
                ready_since = None;
            }
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                let elapsed = start.elapsed().as_secs();
                let hint = if elapsed >= PROCESS_LONG_HINT_SECS {
                    "安装程序仍在处理，首次安装可能需要较长时间"
                } else {
                    "正在处理，请等待完成"
                };
                let _ = window.emit(
                    "install-progress",
                    format!("{label} · 已 {elapsed}s（{hint}）"),
                );
                std::thread::sleep(Duration::from_millis(900));
            }
            Err(e) => {
                log::error!(
                    target: "stacker::installer",
                    "process wait failed: program={program} label={label} error={e}"
                );
                return Err(e.to_string());
            }
        }
    };
    let _ = t_out.join();
    let _ = t_err.join();
    let stderr_text = buf.lock().unwrap().clone();
    if !stderr_text.trim().is_empty() {
        process_log_line(format!("stderr\n{}", stderr_text.trim()));
    }
    process_log_line(format!(
        "process exit success={} code={:?}",
        status.success(),
        status.code()
    ));
    if status.success()
        || (ready_since.is_some() && success_probe.map(|probe| probe()).unwrap_or(false))
    {
        Ok(())
    } else {
        log::error!(
            target: "stacker::installer",
            "process failed: program={program} label={label} code={:?} stderr={}",
            status.code(),
            stderr_text.trim()
        );
        let lines = stderr_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>();
        let tail = lines
            .iter()
            .rev()
            .find(|line| {
                let lower = line.to_ascii_lowercase();
                lower.contains("error:")
                    || lower.contains("failed")
                    || lower.contains("denied")
                    || lower.contains("拒绝访问")
                    || lower.contains("timed out")
                    || lower.contains("timeout")
            })
            .or_else(|| {
                lines.iter().rev().find(|line| {
                    let lower = line.to_ascii_lowercase();
                    !lower.starts_with("info:")
                        && !lower.starts_with("warning:")
                        && !lower.contains("cleaning up")
                })
            })
            .or_else(|| lines.last())
            .copied()
            .unwrap_or("")
            .to_string();
        Err(if tail.is_empty() {
            "执行失败（无输出）".into()
        } else {
            tail
        })
    }
}

#[cfg(windows)]
pub fn git_bash() -> Option<String> {
    // 从 git.exe 路径上推 Git 根目录找 git-bash.exe
    let git = crate::env::resolve_fresh("git.exe")?;
    let root = git.parent()?.parent()?; // ...\Git\cmd\git.exe → ...\Git
    let gb = root.join("git-bash.exe");
    if gb.is_file() {
        return Some(gb.to_string_lossy().into_owned());
    }
    for p in [
        r"C:\Program Files\Git\git-bash.exe",
        r"C:\Program Files (x86)\Git\git-bash.exe",
    ] {
        if std::path::Path::new(p).is_file() {
            return Some(p.to_string());
        }
    }
    None
}

// app 进程的 env 是启动那刻的旧快照；从 Stacker 开的终端会继承它 → 看不到之后新装/新设的
// MAVEN_HOME、PATH 等（"设了默认但 mvn 不好用"就是这个）。这里用注册表最新值覆盖，
// 让"验证"终端和正常新开的终端一致。
#[cfg(windows)]
fn fresh_env_overrides() -> Vec<(String, String)> {
    use crate::winenv::{get_raw_in, Hive};
    let mut v = Vec::new();
    let path = crate::env::fresh_path_dirs()
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(";");
    if !path.is_empty() {
        v.push(("PATH".to_string(), path));
    }
    for name in [
        "JAVA_HOME",
        "MAVEN_HOME",
        "M2_HOME",
        "GRADLE_HOME",
        "GOROOT",
        "GOPATH",
        "PYENV",
        "PYENV_HOME",
        "PYENV_ROOT",
        "FNM_DIR",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUSTUP_DIST_SERVER",
        "RUSTUP_UPDATE_ROOT",
    ] {
        if let Some(val) = get_raw_in(Hive::User, name).or_else(|| get_raw_in(Hive::System, name)) {
            v.push((name.to_string(), val));
        }
    }
    v
}

#[derive(serde::Serialize)]
pub struct EcosystemActivationCommands {
    pub powershell: String,
    pub gitbash: String,
    pub cmd: String,
}

#[tauri::command]
pub fn ecosystem_activation_commands(
    ecosystem: String,
) -> Result<EcosystemActivationCommands, String> {
    let names: &[&str] = match ecosystem.as_str() {
        "git" => &[],
        "python" => &["PYENV", "PYENV_HOME", "PYENV_ROOT"],
        "node" => &["FNM_DIR"],
        "java" => &["JAVA_HOME"],
        "maven" => &["MAVEN_HOME", "M2_HOME", "JAVA_HOME"],
        "gradle" => &["GRADLE_HOME", "JAVA_HOME"],
        "go" => &["GOROOT", "GOPATH"],
        "rust" => &[
            "CARGO_HOME",
            "RUSTUP_HOME",
            "RUSTUP_DIST_SERVER",
            "RUSTUP_UPDATE_ROOT",
        ],
        _ => return Err("未知生态类型".into()),
    };
    let all = fresh_env_overrides();
    let selected = all
        .into_iter()
        .filter(|(key, _)| key == "PATH" || names.contains(&key.as_str()))
        .collect::<Vec<_>>();
    if !selected.iter().any(|(key, _)| key == "PATH") {
        return Err("无法读取当前用户与系统 PATH。".into());
    }

    let powershell = selected
        .iter()
        .map(|(key, value)| format!("$env:{key}='{}'", value.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join("; ");
    let cmd = selected
        .iter()
        .map(|(key, value)| format!("set \"{key}={value}\""))
        .collect::<Vec<_>>()
        .join(" & ");
    let gitbash = selected
        .iter()
        .map(|(key, value)| {
            let escaped = value.replace('\'', "'\\''");
            if key == "PATH" {
                format!("export PATH=\"$(cygpath -p -u '{escaped}')\"")
            } else {
                format!("export {key}='{escaped}'")
            }
        })
        .collect::<Vec<_>>()
        .join("; ");

    Ok(EcosystemActivationCommands {
        powershell,
        gitbash,
        cmd,
    })
}

#[cfg(windows)]
fn windows_terminal() -> Option<String> {
    crate::env::resolve_fresh("wt.exe")
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|p| {
                PathBuf::from(p)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join("wt.exe")
            })
        })
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn apply_fresh_env_to_command(c: &mut std::process::Command) {
    for (k, val) in fresh_env_overrides() {
        c.env(k, val);
    }
}

#[cfg(not(windows))]
fn apply_fresh_env_to_command(_: &mut std::process::Command) {}

#[cfg(not(windows))]
fn fresh_env_overrides() -> Vec<(String, String)> {
    std::env::var("PATH")
        .map(|path| vec![("PATH".to_string(), path)])
        .unwrap_or_default()
}

#[cfg(not(windows))]
pub fn git_bash() -> Option<String> {
    None
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0b0000_1111) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0b0011_1111) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn powershell_encoded_command(script: &str) -> String {
    let bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    base64_encode(&bytes)
}

fn powershell_launch_script(cwd: &str, command: Option<&str>) -> String {
    let prefix = format!(
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)\n$OutputEncoding=[Console]::OutputEncoding\nchcp 65001 > $null\n$machinePath=[Environment]::ExpandEnvironmentVariables([Environment]::GetEnvironmentVariable('Path','Machine'))\n$userPath=[Environment]::ExpandEnvironmentVariables([Environment]::GetEnvironmentVariable('Path','User'))\n$env:Path=(@($machinePath,$userPath) | Where-Object {{ $_ }}) -join ';'\nSet-Location -LiteralPath '{}'",
        cwd.replace('\'', "''")
    );
    match command {
        Some(command) => format!("{prefix}\n{command}"),
        None => prefix,
    }
}

/// A new terminal starts in the user's home folder, not next to Stacker's executable, so
/// agents started there do not file their sessions under Stacker's install folder.
fn home_or_app_dir() -> String {
    dirs::home_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(app_dir)
}

/// 打开一个终端窗口（powershell / gitbash / cmd），工作目录默认用户主目录。
#[tauri::command]
pub fn open_shell(
    kind: String,
    cwd: Option<String>,
    command: Option<String>,
) -> Result<(), String> {
    let cwd = cwd
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(home_or_app_dir);
    let command = command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_shell_launch_command)
        .transpose()?;
    launch_shell(&kind, &cwd, command.as_deref())
}

/// Runs `command` in a PowerShell terminal the user sees, in their home folder.
pub(crate) fn open_agent_terminal(command: &str, title: &str) -> Result<(), String> {
    launch_shell_titled("powershell", &home_or_app_dir(), Some(command), title)
}

#[tauri::command]
pub fn open_ecosystem_verify_shell(kind: String, ecosystem: String) -> Result<(), String> {
    // A Mac's Terminal runs the same sh commands Git Bash gets; its own shell stays open after.
    #[cfg(target_os = "macos")]
    let command = verification_command("gitbash", &ecosystem)?
        .trim_end_matches("; exec bash -i")
        .to_string();
    #[cfg(not(target_os = "macos"))]
    let command = verification_command(&kind, &ecosystem)?;
    launch_shell(&kind, &home_or_app_dir(), Some(&command))
}

fn launch_shell(kind: &str, cwd: &str, command: Option<&str>) -> Result<(), String> {
    let title = if command.is_some() {
        "Stacker Verify"
    } else {
        "Stacker Terminal"
    };
    launch_shell_titled(kind, cwd, command, title)
}

/// A single-quoted word for sh: everything inside stays literal.
#[cfg(target_os = "macos")]
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// macOS: Terminal opens a `.command` file and runs it in a new window, with no permission
/// to ask for; the script starts in `cwd`, runs `command`, then leaves the user's own login
/// shell open. Every terminal kind asked for is this one.
#[cfg(target_os = "macos")]
fn launch_shell_titled(
    _kind: &str,
    cwd: &str,
    command: Option<&str>,
    title: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let script = std::env::temp_dir().join(format!(
        "stacker-terminal-{}.command",
        chrono::Local::now().format("%Y%m%d%H%M%S%3f")
    ));
    let mut body = String::from("#!/bin/sh\n");
    // Gone before anything can fail: it holds the account's variables and the proxy.
    body.push_str(&format!("rm -f {}\n", sh_quote(&script.to_string_lossy())));
    body.push_str(&format!("printf '\\033]0;%s\\007' {}\n", sh_quote(title)));
    body.push_str(&format!("cd {} || exit 1\n", sh_quote(cwd)));
    if let Some(command) = command {
        body.push_str(&format!("{command}\n"));
    }
    body.push_str("exec \"${SHELL:-/bin/zsh}\" -l\n");
    std::fs::write(&script, body).map_err(|e| format!("无法准备终端脚本：{e}"))?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("无法准备终端脚本：{e}"))?;
    std::process::Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(&script)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开终端失败：{e}"))
}

#[cfg(not(target_os = "macos"))]
fn launch_shell_titled(
    kind: &str,
    cwd: &str,
    command: Option<&str>,
    title: &str,
) -> Result<(), String> {
    let mut c = std::process::Command::new("cmd");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
        apply_fresh_env_to_command(&mut c); // 注入注册表最新 env
    }
    match kind {
        "powershell" => {
            let ps = powershell_launch_script(cwd, command);
            let encoded = powershell_encoded_command(&ps);
            #[cfg(windows)]
            if let Some(wt) = windows_terminal() {
                let mut wt_cmd = std::process::Command::new(wt);
                apply_fresh_env_to_command(&mut wt_cmd);
                wt_cmd.args([
                    "new-tab",
                    "--title",
                    title,
                    "powershell.exe",
                    "-NoExit",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &encoded,
                ]);
                wt_cmd.spawn().map_err(|e| e.to_string())?;
                return Ok(());
            }
            c.args([
                "/c",
                "start",
                "",
                "powershell.exe",
                "-NoExit",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encoded,
            ]);
        }
        "cmd" => {
            if let Some(command) = command {
                let script = std::env::temp_dir().join(format!(
                    "stacker-verify-{}.cmd",
                    chrono::Local::now().format("%Y%m%d%H%M%S%3f")
                ));
                let title = cmd_echo_escape(&cmd_text(title));
                let body = format!(
                    "@echo off\r\n\
                     title {title}\r\n\
                     {command}\r\n\
                     echo.\r\n\
                     echo Verification finished. You can continue using this shell.\r\n\
                     cmd /k\r\n"
                );
                fs::write(&script, body).map_err(|e| e.to_string())?;
                let script_arg = script.to_string_lossy().into_owned();
                c.args(["/c", "start", "", &script_arg]);
            } else {
                c.args(["/c", "start", "", "cmd.exe", "/k"]);
            }
            // The folder is the window's working directory, never text cmd parses.
            if !cwd.is_empty() {
                c.current_dir(cwd);
            }
        }
        "gitbash" => {
            #[cfg(windows)]
            {
                let gb = git_bash().ok_or("未找到 Git Bash（git-bash.exe）")?;
                if let Some(command) = command {
                    let cwd = cwd.replace('\'', "'\\''");
                    let bash_command =
                        format!("cd \"$(cygpath -u '{cwd}')\"; {command}; exec bash --login -i");
                    c.args(["/c", "start", "", &gb, "-lc", &bash_command]);
                } else {
                    c.args(["/c", "start", "", &gb, &format!("--cd={cwd}")]);
                }
            }
            #[cfg(not(windows))]
            {
                return Err("仅 Windows".into());
            }
        }
        _ => return Err("未知 shell".into()),
    }
    c.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn verification_command(kind: &str, ecosystem: &str) -> Result<String, String> {
    let (label, commands): (&str, &[&str]) = match ecosystem {
        "python" => (
            "Python",
            &[
                "python --version",
                "pip --version",
                "where python",
                "where pip",
            ],
        ),
        "php" => (
            "PHP",
            &[
                "php -v",
                "php --ini",
                "composer --version",
                "where php",
                "where composer",
            ],
        ),
        "node" => ("Node.js", &["node -v", "npm -v", "where node", "where npm"]),
        "java" => (
            "Java",
            &[
                "java -version",
                "javac -version",
                "echo %JAVA_HOME%",
                "where java",
                "where javac",
            ],
        ),
        "maven" => ("Maven", &["mvn -v", "echo %MAVEN_HOME%", "where mvn"]),
        "gradle" => (
            "Gradle",
            &["gradle -v", "echo %GRADLE_HOME%", "where gradle"],
        ),
        "go" => (
            "Go",
            &[
                "go version",
                "go env GOROOT",
                "go env GOPATH",
                "go env GOPROXY",
                "where go",
            ],
        ),
        "rust" => (
            "Rust",
            &[
                "rustc --version",
                "cargo --version",
                "rustup show",
                "where rustc",
                "where cargo",
                "where rustup",
            ],
        ),
        "git" => (
            "Git",
            &[
                "git --version",
                "git config --global --get user.name",
                "git config --global --get user.email",
                "git config --global --get credential.helper",
                "where git",
            ],
        ),
        _ => return Err("未知生态类型".into()),
    };

    match kind {
        "powershell" => {
            let mut parts = vec![format!(
                "Write-Host 'Stacker environment verification: {label}'"
            )];
            if ecosystem == "node" {
                parts.push("$env:COREPACK_ENABLE_DOWNLOAD_PROMPT='0'".into());
            }
            for command in commands {
                parts.push(format!(
                    "Write-Host '{}:'",
                    verification_step_label(command)
                ));
                parts.push(command.replace("where ", "where.exe "));
            }
            if ecosystem == "node" {
                parts.push("Write-Host 'pnpm:'; if (Get-Command pnpm -ErrorAction SilentlyContinue) { pnpm -v; if ($LASTEXITCODE -ne 0) { Write-Host 'not installed or not prepared by Corepack' } } else { Write-Host 'not installed' }".into());
                parts.push("Write-Host 'Yarn:'; if (Get-Command yarn -ErrorAction SilentlyContinue) { yarn -v; if ($LASTEXITCODE -ne 0) { Write-Host 'not installed or not prepared by Corepack' } } else { Write-Host 'not installed' }".into());
            }
            parts.push("Write-Host ''".into());
            parts.push("Write-Host 'Verification finished. Review the output above.'".into());
            Ok(parts.join("; "))
        }
        "cmd" => {
            let mut parts = vec![format!("echo Stacker environment verification: {label}")];
            if ecosystem == "node" {
                parts.push("set COREPACK_ENABLE_DOWNLOAD_PROMPT=0".into());
            }
            for command in commands {
                parts.push(format!("echo {}:", verification_step_label(command)));
                parts.push(command.to_string());
            }
            if ecosystem == "node" {
                parts.push("echo pnpm:".into());
                parts.push("(where pnpm >nul 2>nul && (pnpm -v || echo not installed or not prepared by Corepack)) || echo not installed".into());
                parts.push("echo Yarn:".into());
                parts.push("(where yarn >nul 2>nul && (yarn -v || echo not installed or not prepared by Corepack)) || echo not installed".into());
            }
            Ok(parts.join(" & "))
        }
        "gitbash" => {
            let mut parts = vec![format!("echo 'Stacker environment verification: {label}'")];
            if ecosystem == "node" {
                parts.push("export COREPACK_ENABLE_DOWNLOAD_PROMPT=0".into());
            }
            for command in commands {
                parts.push(format!("echo '{}:'", verification_step_label(command)));
                let mapped = if let Some(rest) = command.strip_prefix("where ") {
                    format!("command -v {rest}")
                } else if *command == "echo %JAVA_HOME%" {
                    "echo \"$JAVA_HOME\"".into()
                } else if *command == "echo %MAVEN_HOME%" {
                    "echo \"$MAVEN_HOME\"".into()
                } else if *command == "echo %GRADLE_HOME%" {
                    "echo \"$GRADLE_HOME\"".into()
                } else {
                    command.to_string()
                };
                parts.push(mapped);
            }
            if ecosystem == "node" {
                parts.push("echo 'pnpm:'".into());
                parts.push("if command -v pnpm >/dev/null 2>&1; then pnpm -v || echo 'not installed or not prepared by Corepack'; else echo 'not installed'; fi".into());
                parts.push("echo 'Yarn:'".into());
                parts.push("if command -v yarn >/dev/null 2>&1; then yarn -v || echo 'not installed or not prepared by Corepack'; else echo 'not installed'; fi".into());
            }
            parts.push("echo".into());
            parts.push("echo 'Verification finished. You can continue using this shell.'".into());
            parts.push("exec bash -i".into());
            Ok(parts.join("; "))
        }
        _ => Err("未知 shell".into()),
    }
}

fn verification_step_label(command: &str) -> &'static str {
    match command {
        "python --version" => "Python",
        "pip --version" => "pip",
        "where python" => "Python path",
        "where pip" => "pip path",
        "php -v" => "PHP",
        "php --ini" => "PHP configuration",
        "composer --version" => "Composer",
        "where php" => "PHP path",
        "where composer" => "Composer path",
        "node -v" => "Node.js",
        "npm -v" => "npm",
        "where node" => "Node.js path",
        "where npm" => "npm path",
        "java -version" => "Java",
        "javac -version" => "javac",
        "echo %JAVA_HOME%" => "JAVA_HOME",
        "where java" => "Java path",
        "where javac" => "javac path",
        "mvn -v" => "Maven",
        "echo %MAVEN_HOME%" => "MAVEN_HOME",
        "where mvn" => "Maven path",
        "gradle -v" => "Gradle",
        "echo %GRADLE_HOME%" => "GRADLE_HOME",
        "where gradle" => "Gradle path",
        "go version" => "Go",
        "go env GOROOT" => "GOROOT",
        "go env GOPATH" => "GOPATH",
        "go env GOPROXY" => "GOPROXY",
        "where go" => "Go path",
        "rustc --version" => "rustc",
        "cargo --version" => "Cargo",
        "rustup show" => "rustup show",
        "where rustc" => "rustc path",
        "where cargo" => "Cargo path",
        "where rustup" => "rustup path",
        "git --version" => "Git",
        "git config --global --get user.name" => "Global user.name",
        "git config --global --get user.email" => "Global user.email",
        "git config --global --get credential.helper" => "Credential helper",
        "where git" => "Git path",
        _ => "Command",
    }
}

#[allow(dead_code)]
pub(crate) fn open_scoped_shell(
    kind: &str,
    cwd: Option<&str>,
    title: &str,
    environment: &[(String, String)],
) -> Result<(), String> {
    open_scoped_shell_with_intro(kind, cwd, title, environment, &[])
}

pub(crate) fn open_scoped_shell_with_intro(
    kind: &str,
    cwd: Option<&str>,
    title: &str,
    environment: &[(String, String)],
    intro_lines: &[String],
) -> Result<(), String> {
    let cwd = cwd
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(app_dir)
        });
    if !std::path::Path::new(&cwd).is_dir() {
        return Err("所选终端工作目录不存在。".into());
    }
    validate_scoped_shell_values(title, environment)?;

    // macOS: one Terminal window with the variables exported and the intro printed.
    #[cfg(target_os = "macos")]
    {
        let _ = kind;
        let mut lines: Vec<String> = environment
            .iter()
            .map(|(key, value)| format!("export {key}={}", sh_quote(value)))
            .collect();
        for line in intro_lines {
            lines.push(format!("printf '%s\\n' {}", sh_quote(line)));
        }
        return launch_shell_titled("zsh", &cwd, Some(&lines.join("\n")), title);
    }

    #[allow(unreachable_code)]
    match kind {
        "powershell" => {
            let mut script = powershell_launch_script(&cwd, None);
            script.push_str(&format!(
                "\n$Host.UI.RawUI.WindowTitle='{}'",
                title.replace('\'', "''")
            ));
            for (key, value) in environment {
                script.push_str(&format!("\n$env:{}='{}'", key, value.replace('\'', "''")));
            }
            if !intro_lines.is_empty() {
                script.push_str("\nWrite-Host ''");
                for line in intro_lines {
                    script.push_str(&format!("\nWrite-Host '{}'", line.replace('\'', "''")));
                }
                script.push_str("\nWrite-Host ''");
            }
            let encoded = powershell_encoded_command(&script);
            #[cfg(windows)]
            if let Some(wt) = windows_terminal() {
                let mut command = std::process::Command::new(wt);
                apply_fresh_env_to_command(&mut command);
                command.args([
                    "-w",
                    "new",
                    "new-tab",
                    "--title",
                    title,
                    "powershell.exe",
                    "-NoExit",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &encoded,
                ]);
                command.spawn().map_err(|e| e.to_string())?;
                return Ok(());
            }
            let mut command = std::process::Command::new("cmd.exe");
            command.args([
                "/c",
                "start",
                "",
                "powershell.exe",
                "-NoExit",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                &encoded,
            ]);
            apply_fresh_env_to_command(&mut command);
            command.spawn().map_err(|e| e.to_string())?;
        }
        "cmd" => {
            // The variables and the folder reach the window through its environment and
            // working directory; only the cmd-safe title and intro go on its command line.
            let title = cmd_text(title);
            let mut setup = vec![format!("title {}", cmd_echo_escape(&title))];
            for line in intro_lines {
                setup.push(format!("echo {}", cmd_echo_escape(&cmd_text(line))));
            }
            if !intro_lines.is_empty() {
                setup.push("echo.".into());
            }
            let mut command = std::process::Command::new("cmd.exe");
            // `start` gets an empty title: one passed here is parsed by cmd, so a title such
            // as `R&D` would run `D`. The `title` line above names the window instead.
            command.args(["/c", "start", "", "cmd.exe", "/k", &setup.join(" && ")]);
            command.current_dir(&cwd);
            apply_fresh_env_to_command(&mut command);
            command.envs(environment.iter().map(|(k, v)| (k, v)));
            command.spawn().map_err(|e| e.to_string())?;
        }
        "gitbash" => {
            let git_bash = git_bash().ok_or("未找到 Git Bash（git-bash.exe）。")?;
            // Values travel in the environment; the bash line itself is fixed text, so
            // nothing from outside is parsed by cmd or bash.
            let mut setup = vec![
                "cd \"$STACKER_SHELL_CWD\"".to_string(),
                "printf '\\033]0;%s\\007' \"$STACKER_SHELL_TITLE\"".to_string(),
            ];
            if !intro_lines.is_empty() {
                setup.push("printf '%s\\n\\n' \"$STACKER_SHELL_INTRO\"".into());
            }
            setup.push("unset STACKER_SHELL_CWD STACKER_SHELL_TITLE STACKER_SHELL_INTRO".into());
            setup.push("exec bash -i".into());
            let mut command = std::process::Command::new("cmd.exe");
            // An empty `start` title, as for cmd: the printf above names the window.
            command.args(["/c", "start", "", &git_bash, "-lc", &setup.join("; ")]);
            command.current_dir(&cwd);
            apply_fresh_env_to_command(&mut command);
            command.envs(environment.iter().map(|(k, v)| (k, v)));
            command.env("STACKER_SHELL_CWD", &cwd);
            command.env("STACKER_SHELL_TITLE", title);
            command.env("STACKER_SHELL_INTRO", intro_lines.join("\n"));
            command.spawn().map_err(|e| e.to_string())?;
        }
        _ => return Err("不支持的终端类型。".into()),
    }
    Ok(())
}

/// Text for a cmd command line with what cmd cannot carry safely taken out: quotes, which
/// would end the quoted argument, and percent signs, which expand variables.
fn cmd_text(value: &str) -> String {
    value.chars().filter(|c| !matches!(c, '"' | '%')).collect()
}

fn cmd_echo_escape(value: &str) -> String {
    value
        .replace('^', "^^")
        .replace('&', "^&")
        .replace('|', "^|")
        .replace('<', "^<")
        .replace('>', "^>")
}

fn validate_scoped_shell_values(
    title: &str,
    environment: &[(String, String)],
) -> Result<(), String> {
    if title.is_empty() || title.len() > 100 || title.chars().any(char::is_control) {
        return Err("终端标题格式不正确。".into());
    }
    for (key, value) in environment {
        if key.is_empty()
            || !key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            || value.len() > 512
            || value.chars().any(char::is_control)
        {
            return Err("终端账号上下文包含无效内容。".into());
        }
    }
    Ok(())
}

fn validate_shell_launch_command(command: &str) -> Result<String, String> {
    if command.len() > 80 {
        return Err("启动命令过长".into());
    }
    // Plain words separated by single spaces, e.g. `dsh web`; no shell syntax.
    let plain_word = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if command.split(' ').all(plain_word) {
        Ok(command.to_string())
    } else {
        Err("启动命令包含不支持的字符".into())
    }
}

#[derive(serde::Serialize)]
pub struct ShellAvail {
    pub powershell: bool,
    pub gitbash: bool,
    pub cmd: bool,
}

/// 本机各终端是否可用：PowerShell / cmd 在 Windows 上恒有；Git Bash 取决于是否装了 Git for Windows。
#[tauri::command]
pub fn shells_available() -> ShellAvail {
    #[cfg(windows)]
    {
        ShellAvail {
            powershell: true,
            gitbash: git_bash().is_some(),
            cmd: true,
        }
    }
    #[cfg(not(windows))]
    {
        ShellAvail {
            powershell: false,
            gitbash: false,
            cmd: false,
        }
    }
}

fn dl_candidates(url: &str) -> Vec<String> {
    vec![url.to_string()]
}

fn host_of(u: &str) -> String {
    u.split('/').nth(2).unwrap_or(u).to_string()
}

fn retryable_request_error(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::Transport(_) => true,
        ureq::Error::Status(code, _) => *code == 408 || *code == 429 || *code >= 500,
    }
}

/// Where a partial download and its marker live: beside the target file, so a cancelled or
/// interrupted download can carry on instead of starting from zero.
fn part_paths(target: &Path) -> (PathBuf, PathBuf) {
    let part = PathBuf::from(format!("{}.part", target.display()));
    let meta = PathBuf::from(format!("{}.part.url", target.display()));
    (part, meta)
}

/// How many bytes of `url` are already downloaded. A marker naming the same URL and total size
/// is what makes the leftover safe to continue; anything else is dropped.
fn resumable_bytes(part: &Path, meta: &Path, url: &str) -> u64 {
    let Ok(marker) = fs::read_to_string(meta) else {
        return 0;
    };
    let mut lines = marker.lines();
    if lines.next() != Some(url) {
        let _ = fs::remove_file(part);
        let _ = fs::remove_file(meta);
        return 0;
    }
    let total: u64 = lines.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    // A part that already claims to be complete is not trustworthy: start over.
    if total == 0 || have == 0 || have >= total {
        let _ = fs::remove_file(part);
        let _ = fs::remove_file(meta);
        return 0;
    }
    have
}

/// The full size a `206 Partial Content` reply says the file has.
fn range_total(header: Option<&str>) -> Option<u64> {
    header?.rsplit('/').next()?.trim().parse().ok()
}

/// Download a file without imposing a total-duration limit. Each configured source is retried
/// once for transient connection/read failures, then the next source is tried. An interrupted
/// or cancelled download keeps its `.part` file, so the next attempt asks the server to carry
/// on from where it stopped (servers that ignore `Range` simply start again).
pub(crate) fn download_file_candidates_with_agent<F>(
    agent: &ureq::Agent,
    candidates: &[String],
    target: &Path,
    minimum_size: u64,
    mut progress: F,
) -> Result<String, String>
where
    F: FnMut(String),
{
    let mut last_error = String::new();
    let _ = fs::remove_file(target);
    let (part, meta) = part_paths(target);

    for (source_index, url) in candidates.iter().enumerate() {
        let host = host_of(url);
        for attempt in 1..=DOWNLOAD_ATTEMPTS_PER_SOURCE {
            if op_cancelled() {
                return Err("下载已取消".into());
            }

            let resume_from = resumable_bytes(&part, &meta, url);
            progress(if resume_from > 0 {
                format!(
                    "正在连接 {host}，从已下载的 {:.1} MB 继续…",
                    resume_from as f64 / 1_048_576.0
                )
            } else {
                format!(
                    "正在连接 {host}（源 {}/{}, 第 {attempt} 次）…",
                    source_index + 1,
                    candidates.len()
                )
            });
            log::debug!(
                target: "stacker::download",
                "request start host={host} source_index={} attempt={attempt} target={}",
                source_index + 1,
                target.display()
            );

            let mut request = agent
                .get(url)
                .set("User-Agent", "Stacker")
                .set("Accept", "application/octet-stream");
            if resume_from > 0 {
                request = request.set("Range", &format!("bytes={resume_from}-"));
            }
            let response = match request.call() {
                Ok(response) => response,
                Err(error) => {
                    let retryable = retryable_request_error(&error);
                    last_error = error.to_string();
                    log::warn!(
                        target: "stacker::download",
                        "request failed host={host} attempt={attempt} retryable={retryable} error={error}"
                    );
                    if retryable && attempt < DOWNLOAD_ATTEMPTS_PER_SOURCE {
                        progress(format!("连接 {host} 失败，正在重试…"));
                        std::thread::sleep(Duration::from_millis(800));
                        continue;
                    }
                    break;
                }
            };

            // 206 means the server continues the earlier download; anything else starts over.
            let continuing = response.status() == 206 && resume_from > 0;
            let length = response
                .header("Content-Length")
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            let total = if continuing {
                range_total(response.header("Content-Range"))
                    .unwrap_or_else(|| resume_from + length)
            } else {
                length
            };
            let already = if continuing { resume_from } else { 0 };
            if total > 0 {
                let _ = fs::write(&meta, format!("{url}\n{total}\n"));
            }
            let mut reader = response.into_reader();
            let mut output = match fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(continuing)
                .truncate(!continuing)
                .open(&part)
            {
                Ok(file) => file,
                Err(error) => return Err(format!("无法创建下载临时文件：{error}")),
            };
            let mut buffer = vec![0u8; 64 * 1024];
            let mut received = already;
            let mut last_reported_bytes = already;
            let mut last_reported_at = Instant::now();
            let started_at = Instant::now();
            let mut transfer_error = None;

            loop {
                if op_cancelled() {
                    let _ = output.flush();
                    drop(output);
                    // The part file stays: the next run continues from here.
                    return Err("下载已取消".into());
                }
                let count = match reader.read(&mut buffer) {
                    Ok(count) => count,
                    Err(error) => {
                        transfer_error = Some(format!("连接中断：{error}"));
                        break;
                    }
                };
                if count == 0 {
                    break;
                }
                if let Err(error) = output.write_all(&buffer[..count]) {
                    drop(output);
                    return Err(format!("写入下载文件失败：{error}"));
                }
                received += count as u64;
                if received.saturating_sub(last_reported_bytes) >= 512 * 1024
                    || last_reported_at.elapsed() >= Duration::from_secs(1)
                {
                    last_reported_bytes = received;
                    last_reported_at = Instant::now();
                    let elapsed = started_at.elapsed().as_secs();
                    let speed = (received - already) as f64
                        / started_at.elapsed().as_secs_f64().max(0.001)
                        / 1_048_576.0;
                    let message = if total > 0 {
                        format!(
                            "正在下载 {:.0}% · {:.1}/{:.1} MB · {speed:.1} MB/s · 已 {elapsed}s",
                            received as f64 * 100.0 / total as f64,
                            received as f64 / 1_048_576.0,
                            total as f64 / 1_048_576.0
                        )
                    } else {
                        format!(
                            "正在下载 {:.1} MB · {speed:.1} MB/s · 已 {elapsed}s",
                            received as f64 / 1_048_576.0
                        )
                    };
                    progress(message);
                }
            }

            if let Err(error) = output.flush() {
                drop(output);
                return Err(format!("保存下载文件失败：{error}"));
            }
            drop(output);

            if transfer_error.is_none() && total > 0 && received != total {
                transfer_error = Some(format!(
                    "文件不完整：应下载 {total} 字节，实际收到 {received} 字节"
                ));
            }
            if transfer_error.is_none() && received < minimum_size {
                transfer_error = Some(format!("文件大小异常：仅收到 {received} 字节"));
            }

            if let Some(error) = transfer_error {
                last_error = error;
                // An incomplete part is what the next attempt continues from; a file that is
                // simply too small is junk.
                if received < minimum_size {
                    let _ = fs::remove_file(&part);
                    let _ = fs::remove_file(&meta);
                }
                log::warn!(
                    target: "stacker::download",
                    "transfer failed host={host} attempt={attempt} received_bytes={received} error={last_error}"
                );
                if attempt < DOWNLOAD_ATTEMPTS_PER_SOURCE {
                    progress(format!("从 {host} 下载中断，正在重试…"));
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                }
                break;
            }

            if let Err(error) = fs::rename(&part, target) {
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&meta);
                return Err(format!("保存下载文件失败：{error}"));
            }
            let _ = fs::remove_file(&meta);
            progress(format!(
                "下载完成 · {:.1} MB",
                received as f64 / 1_048_576.0
            ));
            log::info!(
                target: "stacker::download",
                "download complete host={host} bytes={received} target={}",
                target.display()
            );
            return Ok(host);
        }

        if source_index + 1 < candidates.len() {
            progress(format!("{host} 下载失败，正在切换备用源…"));
        }
    }

    let _ = fs::remove_file(target);
    Err(if last_error.is_empty() {
        "没有可用的下载地址".into()
    } else {
        format!("所有下载地址均失败：{last_error}")
    })
}

/// 下载 url 的 zip 到 dest_dir 并解压。进度走 "install-progress" 事件（百分比 / __done__）。
/// 异步包装：放后台线程，避免阻塞主线程导致界面"未响应"。
#[tauri::command]
pub async fn installer_download(
    window: tauri::Window,
    url: String,
    dest_dir: String,
    strip_top: bool,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || download_impl(window, url, dest_dir, strip_top))
        .await
        .map_err(|e| e.to_string())?
}

/// 同步实现（供 fnm/pyenv 等在自己的后台线程里直接调用）。
pub fn download_impl(
    window: tauri::Window,
    url: String,
    dest_dir: String,
    strip_top: bool,
) -> Result<String, String> {
    download_impl_candidates(window, dl_candidates(&url), dest_dir, strip_top)
}

/// 同步实现：按调用方给出的候选 URL 顺序下载并解压。用于明确选择官方/镜像。
pub fn download_impl_candidates(
    window: tauri::Window,
    candidates: Vec<String>,
    dest_dir: String,
    strip_top: bool,
) -> Result<String, String> {
    op_reset();
    let source_hosts = candidates
        .iter()
        .map(|url| host_of(url))
        .collect::<Vec<_>>();
    log::info!(
        "runtime download started: sources={source_hosts:?} destination={dest_dir} strip_top={strip_top}"
    );
    let agent = crate::agents::net::http()
        .timeout_connect(Duration::from_secs(DOWNLOAD_STALL_TIMEOUT_SECS))
        .timeout_read(Duration::from_secs(DOWNLOAD_STALL_TIMEOUT_SECS))
        .timeout_write(Duration::from_secs(DOWNLOAD_STALL_TIMEOUT_SECS))
        .build();
    let archive = std::env::temp_dir().join(format!(
        "stacker_download_{}_{}.zip",
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    download_file_candidates_with_agent(&agent, &candidates, &archive, 1, |message| {
        let _ = window.emit("install-progress", message);
    })
    .map_err(|error| {
        log::error!(
            "runtime download failed: sources={source_hosts:?} destination={dest_dir} error={error}"
        );
        error
    })?;

    let _ = window.emit("install-progress", "正在解压…".to_string());
    let extraction = extract_zip(&archive, Path::new(&dest_dir), strip_top).map_err(|error| {
        log::error!(
            "runtime extraction failed: sources={source_hosts:?} destination={dest_dir} error={error}"
        );
        format!("解压失败：{error}")
    });
    let _ = fs::remove_file(&archive);
    extraction?;
    let _ = window.emit("install-progress", "__done__".to_string());
    log::info!("runtime download completed: sources={source_hosts:?} destination={dest_dir}");
    Ok(dest_dir)
}

/// 解压编译进程序的内置 zip 资源。用于首次安装版本管理工具，避免干净机卡在联网下载。
pub fn extract_embedded_zip(
    window: tauri::Window,
    bytes: &[u8],
    label: &str,
    dest_dir: String,
    strip_top: bool,
) -> Result<String, String> {
    op_reset();
    if op_cancelled() {
        return Err("已取消".into());
    }
    let _ = window.emit("install-progress", format!("正在安装内置{label}…"));
    let tmp = std::env::temp_dir().join(format!(
        "stacker_embedded_{}_{}_{}.zip",
        label.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|', ' '], "_"),
        std::process::id(),
        chrono::Local::now().timestamp_millis()
    ));
    {
        let mut out = fs::File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
        out.write_all(bytes)
            .map_err(|e| format!("写入内置资源失败：{e}"))?;
    }
    let _ = window.emit("install-progress", "正在解压内置工具…".to_string());
    let result = extract_zip(&tmp, Path::new(&dest_dir), strip_top)
        .map_err(|e| format!("解压内置{label}失败：{e}"));
    let _ = fs::remove_file(&tmp);
    result?;
    let _ = window.emit("install-progress", "__done__".to_string());
    Ok(dest_dir)
}

#[cfg(test)]
mod tests {
    use super::{
        diagnostic_excerpt, download_file_candidates_with_agent, managed_storage_root_for, op_reset,
    };
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn every_cmd_start_gets_an_empty_title() {
        // `cmd /c start <title>` parses the title: `R&D` would run `D`. Windows are named
        // from inside the shell instead, so every `start` here takes "" as its title.
        let source = include_str!("installer.rs");
        let starts: Vec<&str> = source
            .split("\"start\",")
            .skip(1)
            .map(|rest| rest.trim_start().split(',').next().unwrap_or_default())
            .collect();
        assert!(starts.len() >= 6, "{starts:?}");
        assert!(starts.iter().all(|title| *title == "\"\""), "{starts:?}");
    }

    #[test]
    fn cmd_text_cannot_end_the_argument_or_expand_variables() {
        let title = super::cmd_echo_escape(&super::cmd_text(r#"x"&calc&rem %PATH% R&D"#));
        assert_eq!(title, "x^&calc^&rem PATH R^&D");
    }

    #[test]
    fn shell_launch_commands_allow_plain_subcommands_only() {
        use super::validate_shell_launch_command;
        assert_eq!(validate_shell_launch_command("dsh web").unwrap(), "dsh web");
        assert!(validate_shell_launch_command("claude").is_ok());
        for bad in [
            "dsh  web",
            " dsh",
            "dsh web;calc",
            "a && b",
            "x | y",
            "$(calc)",
        ] {
            assert!(validate_shell_launch_command(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn task_context_isolates_cancellation_and_logs() {
        use super::{op_cancel, op_cancelled, task_log, with_task_context, TaskContext};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let cancel = Arc::new(AtomicBool::new(false));
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let context = TaskContext {
            cancel: cancel.clone(),
            log: Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
        };
        op_cancel();
        let observed = with_task_context(context, || {
            assert!(!op_cancelled(), "global cancel must not leak into a task");
            assert!(task_log("hello"));
            cancel.store(true, Ordering::SeqCst);
            op_cancelled()
        });
        assert!(observed);
        assert_eq!(*lines.lock().unwrap(), vec!["hello".to_string()]);
        assert!(op_cancelled(), "outside the task the global flag applies");
        assert!(!task_log("ignored"));
        op_reset();
    }

    fn download_test_server(bodies: Vec<&'static [u8]>, declared_length: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {declared_length}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                stream.write_all(body).unwrap();
                stream.flush().unwrap();
            }
        });
        format!("http://{address}/download")
    }

    #[test]
    fn diagnostic_excerpt_keeps_short_output() {
        assert_eq!(
            diagnostic_excerpt("  installer output  "),
            "installer output"
        );
    }

    #[test]
    fn diagnostic_excerpt_limits_large_output_to_its_tail() {
        let input = format!("HEAD{}", "x".repeat(128 * 1024 + 16));
        let excerpt = diagnostic_excerpt(&input);

        assert!(excerpt.starts_with("[installer output truncated;"));
        assert!(!excerpt.contains("HEAD"));
        assert!(excerpt.ends_with('x'));
    }

    #[test]
    fn every_build_installs_into_local_application_data() {
        let local_data = tempfile::tempdir().unwrap();

        let root = managed_storage_root_for(Some(local_data.path().to_path_buf()));

        assert_eq!(root, local_data.path().join("Stacker"));
    }

    #[test]
    fn file_download_retries_truncated_transfers_and_removes_final_partial_file() {
        op_reset();
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(2))
            .timeout_read(Duration::from_secs(2))
            .build();
        let directory = tempfile::tempdir().unwrap();
        let recovered = directory.path().join("recovered.bin");
        let recovery_url = download_test_server(vec![b"bad", b"0123456789"], 10);

        download_file_candidates_with_agent(&agent, &[recovery_url], &recovered, 1, |_| {})
            .expect("the second transfer should recover the download");
        assert_eq!(std::fs::read(&recovered).unwrap(), b"0123456789");

        let failed = directory.path().join("failed.bin");
        let failure_url = download_test_server(vec![b"bad", b"bad"], 10);
        let error = download_file_candidates_with_agent(&agent, &[failure_url], &failed, 1, |_| {})
            .expect_err("two truncated transfers should fail");
        assert!(error.contains("文件不完整") || error.contains("连接中断"));
        assert!(!failed.exists());
    }
}

#[cfg(test)]
mod installer_log_tests {
    use super::{msi_failure_reason, read_installer_log, wait_until_free};
    use std::time::Duration;

    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_is_waited_for_then_used() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"MZ").unwrap();
        // Held the way a scanner holds a new file, let go after a moment.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            drop(held);
        });
        let mut told = 0;
        wait_until_free(&path, Duration::from_secs(10), || told += 1).unwrap();
        release.join().unwrap();
        assert_eq!(told, 1);

        // Never let go: it gives up with a reason instead of waiting forever.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let error = wait_until_free(&path, Duration::from_millis(600), || {}).unwrap_err();
        assert!(error.contains("setup.exe"), "{error}");
        // A free file passes at once and nobody is told.
        drop(_held);
        let mut told = 0;
        wait_until_free(&path, Duration::from_secs(1), || told += 1).unwrap();
        assert_eq!(told, 0);
    }

    #[test]
    fn an_msiexec_log_in_utf16_is_read_and_its_error_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("msi.log");
        let text = "MSI (s) (B8:94): Note: 1: 2205\r\n\
                    Error 1310. Error writing to file: C:/x/python.exe.\r\n\
                    Action ended 05:53:29: InstallFiles. Return value 3.\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&path, bytes).unwrap();

        let read = read_installer_log(&path);
        assert!(read.contains("Error 1310"));
        assert_eq!(
            msi_failure_reason(&read).as_deref(),
            Some("Error 1310. Error writing to file: C:/x/python.exe.")
        );
        // With no numbered error, the failed action stands in.
        assert_eq!(
            msi_failure_reason("Action ended 1: InstallFiles. Return value 3.").as_deref(),
            Some("Action ended 1: InstallFiles. Return value 3.")
        );
        assert_eq!(msi_failure_reason("Note: 1: 2205"), None);
        // A plain UTF-8 log reads as it is.
        std::fs::write(&path, "plain text").unwrap();
        assert_eq!(read_installer_log(&path), "plain text");
    }
}

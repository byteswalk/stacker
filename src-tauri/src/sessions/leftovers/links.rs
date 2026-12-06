//! Which projects a session worked in. A session opened in a project folder works there; one
//! opened in a folder that only holds projects, and every Antigravity session (it records no
//! folder), works in the projects of the files it read or wrote.

use super::scan::{inside, lexical, norm, plain_component, why_skipped, Env};
use crate::sessions::model::{Agent, Session};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

const MARKERS: &[&str] = &[
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "requirements.txt",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
];
const MAX_UP: usize = 12;

/// The nearest folder at or above `path` that holds a project marker.
pub fn project_of(path: &Path, env: &Env) -> Option<PathBuf> {
    let path = lexical(path);
    let mut dir = if path.is_dir() {
        path
    } else {
        path.parent()?.to_path_buf()
    };
    for _ in 0..MAX_UP {
        // A folder the session has since removed (or never created) has no marker; look above it.
        if !dir.exists() {
            dir = dir.parent()?.to_path_buf();
            continue;
        }
        if why_skipped(&dir, env).is_some() {
            return None;
        }
        if MARKERS.iter().any(|m| dir.join(m).exists()) {
            return Some(dir);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

/// An Antigravity argument is JSON text inside the JSON: `"\"C:\\x\""`.
fn decode(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if text.starts_with('"') {
        serde_json::from_str::<String>(text).ok()
    } else {
        Some(text.to_string())
    }
}

fn absolute(text: &str, base: Option<&str>) -> Option<PathBuf> {
    let path = PathBuf::from(text.trim());
    let joined = if path.is_absolute() {
        path
    } else {
        Path::new(base?).join(path)
    };
    Some(lexical(&joined))
}

/// The transcript file `touched` reads.
fn source(session: &Session, env: &Env) -> PathBuf {
    match session.agent {
        Agent::Antigravity if !plain_component(&session.native_id) => PathBuf::new(),
        Agent::Antigravity => {
            let logs = env
                .brain
                .join(&session.native_id)
                .join(".system_generated")
                .join("logs");
            let full = logs.join("transcript_full.jsonl");
            if full.is_file() {
                full
            } else {
                logs.join("transcript.jsonl")
            }
        }
        _ => PathBuf::from(&session.path),
    }
}

/// `workdir: "..."` (or `"workdir": "..."`) with a JS/JSON double-quoted string literal.
fn workdir_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"workdir"?\s*:\s*("(?:[^"\\]|\\.)*")"#).unwrap())
}

/// A patch header path: ends at a real newline, a literal backslash-n escape, a quote or a backtick.
fn patch_file_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\*\*\* (?:Add|Update) File: ((?:[^\r\n"`\\]|\\\\|\\[^nr])+)"#).unwrap()
    })
}

/// The files and folders one transcript says the session touched.
fn touched(session: &Session, env: &Env) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let file = source(session, env);
    let Ok(reader) = crate::sessions::rollout::open(&file) else {
        return found;
    };
    let mut cwd: Option<String> = None;
    for line in reader.split(b'\n').map_while(Result::ok) {
        let interesting = [
            &b"\"tool_use\""[..],
            b"\"cwd\"",
            b"tool_calls",
            b"function_call",
            b"custom_tool_call",
        ]
        .iter()
        .any(|needle| line.windows(needle.len()).any(|w| w == *needle));
        if !interesting {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        match session.agent {
            Agent::Claude => {
                if let Some(c) = v.get("cwd").and_then(Value::as_str) {
                    cwd = Some(c.to_string());
                }
                let items = v.pointer("/message/content").and_then(Value::as_array);
                for item in items.into_iter().flatten() {
                    if item.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    for key in ["file_path", "notebook_path", "path"] {
                        if let Some(p) = item
                            .pointer(&format!("/input/{key}"))
                            .and_then(Value::as_str)
                        {
                            found.extend(absolute(p, cwd.as_deref()));
                        }
                    }
                }
            }
            Agent::Codex => {
                let payload = v.get("payload").cloned().unwrap_or(Value::Null);
                if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                    cwd = Some(c.to_string());
                }
                let args = payload
                    .get("arguments")
                    .or_else(|| payload.get("input"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if payload.get("name").and_then(Value::as_str) == Some("apply_patch") {
                    for rest in args.lines().filter_map(|l| {
                        l.strip_prefix("*** Add File: ")
                            .or_else(|| l.strip_prefix("*** Update File: "))
                    }) {
                        found.extend(absolute(rest, cwd.as_deref()));
                    }
                } else if let Ok(parsed) = serde_json::from_str::<Value>(args) {
                    if let Some(dir) = parsed.get("workdir").and_then(Value::as_str) {
                        found.extend(absolute(dir, cwd.as_deref()));
                    }
                }
                // The newer format: JavaScript text that calls `tools.exec_command({workdir: "..."})`
                // or embeds a patch in a string.
                if args.contains("workdir") {
                    for cap in workdir_re().captures_iter(args) {
                        if let Ok(dir) = serde_json::from_str::<String>(&cap[1]) {
                            found.extend(absolute(&dir, cwd.as_deref()));
                        }
                    }
                }
                if args.contains("*** ") {
                    for cap in patch_file_re().captures_iter(args) {
                        let path = cap[1].replace("\\\\", "\\");
                        if !path.trim().is_empty() {
                            found.extend(absolute(&path, cwd.as_deref()));
                        }
                    }
                }
            }
            _ => {
                for call in v
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    for key in [
                        "Path",
                        "AbsolutePath",
                        "TargetFile",
                        "Workspace",
                        "Cwd",
                        "DirectoryPath",
                    ] {
                        if let Some(p) = call.pointer(&format!("/args/{key}")).and_then(decode) {
                            found.extend(absolute(&p, None));
                        }
                    }
                }
            }
        }
    }
    found
}

type Stamp = (u64, SystemTime);
type Memo = HashMap<PathBuf, (Stamp, Vec<PathBuf>)>;
static TOUCHED: Mutex<Option<Memo>> = Mutex::new(None);

/// `touched`, remembered while the transcript stays the same size and age.
fn touched_cached(session: &Session, env: &Env) -> Vec<PathBuf> {
    let key = source(session, env);
    let stamp = std::fs::metadata(&key)
        .ok()
        .and_then(|m| Some((m.len(), m.modified().ok()?)));
    if let (Some(stamp), Ok(guard)) = (stamp, TOUCHED.lock()) {
        if let Some((seen, paths)) = guard.as_ref().and_then(|m| m.get(&key)) {
            if *seen == stamp {
                return paths.clone();
            }
        }
    }
    let paths = touched(session, env);
    if let (Some(stamp), Ok(mut guard)) = (stamp, TOUCHED.lock()) {
        guard
            .get_or_insert_with(HashMap::new)
            .insert(key, (stamp, paths.clone()));
    }
    paths
}

fn project_of_cached(
    path: &Path,
    env: &Env,
    cache: &mut HashMap<PathBuf, Option<PathBuf>>,
    on_probe: Option<&mut usize>,
) -> Option<PathBuf> {
    let key = match path.parent() {
        Some(parent) if path.extension().is_some() && !path.is_dir() => parent,
        _ => path,
    };
    if let Some(cached) = cache.get(key) {
        return cached.clone();
    }
    if let Some(count) = on_probe {
        *count += 1;
    }
    let found = project_of(key, env);
    cache.insert(key.to_path_buf(), found.clone());
    found
}

/// Every Claude, Codex and Antigravity session with the project roots it worked in.
pub fn link(sessions: &[Session], env: &Env) -> Vec<(String, Vec<PathBuf>)> {
    let mut cache: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    sessions
        .iter()
        .filter(|s| matches!(s.agent, Agent::Claude | Agent::Codex | Agent::Antigravity))
        .map(|s| {
            let cwd = lexical(Path::new(&s.project.path));
            let mut roots: BTreeSet<PathBuf> = BTreeSet::new();
            let own = (!s.project.path.is_empty())
                .then(|| project_of_cached(&cwd, env, &mut cache, None))
                .flatten();
            let inside_cwd = |p: &Path| s.project.path.is_empty() || inside(&norm(p), &norm(&cwd));
            for path in touched_cached(s, env).iter().filter(|p| inside_cwd(p)) {
                roots.extend(project_of_cached(path, env, &mut cache, None));
            }
            roots.extend(own);
            (s.id.clone(), roots.into_iter().collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::catalog::tests_support::session;
    use crate::sessions::model::ProjectRef;
    use std::fs;

    fn env(root: &Path) -> Env {
        Env {
            now: 1_800_000_000,
            temp_claude: root.join("temp").join("claude"),
            file_history: root.join("claude").join("file-history"),
            brain: root.join("antigravity").join("brain"),
            home: root.join("home"),
            protected: vec![
                root.join("claude"),
                root.join("codex"),
                root.join("temp"),
                root.join("antigravity"),
            ],
            running: Vec::new(),
            protection: Default::default(),
        }
    }

    fn project(root: &Path, rel: &str, marker: &str) -> PathBuf {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(marker), "x").unwrap();
        dir
    }

    fn at(agent: Agent, id: &str, cwd: &Path, transcript: &Path) -> Session {
        let mut s = session(id);
        s.agent = agent;
        s.native_id = id.into();
        s.path = transcript.to_string_lossy().into_owned();
        s.project = ProjectRef {
            key: cwd.to_string_lossy().into_owned(),
            name: String::new(),
            path: cwd.to_string_lossy().into_owned(),
            exists: true,
        };
        s
    }

    #[test]
    fn the_nearest_marked_folder_is_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let outer = project(dir.path(), "work/app", ".git");
        let inner = project(dir.path(), "work/app/engine", "Cargo.toml");
        fs::create_dir_all(inner.join("src")).unwrap();
        assert_eq!(
            project_of(&inner.join("src").join("main.rs"), &e),
            Some(inner.clone())
        );
        assert_eq!(project_of(&outer.join("README.md"), &e), Some(outer));
        assert_eq!(
            project_of(&dir.path().join("home").join("notes.txt"), &e),
            None
        );
    }

    #[test]
    fn a_session_in_a_folder_of_projects_links_to_the_ones_it_touched() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "package.json");
        let b = project(dir.path(), "work/b", "Cargo.toml");
        project(dir.path(), "work/c", "go.mod");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("claude").join("s1.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = |p: &Path| {
            serde_json::json!({"cwd": parent, "message": {"content": [{"type": "tool_use", "name": "Edit", "input": {"file_path": p}}]}}).to_string()
        };
        fs::write(
            &transcript,
            format!(
                "{}\n{}\n",
                line(&a.join("x.ts")),
                line(&b.join("src").join("y.rs"))
            ),
        )
        .unwrap();
        let links = link(&[at(Agent::Claude, "s1", &parent, &transcript)], &e);
        assert_eq!(links, vec![("s1".to_string(), vec![a, b])]);
    }

    #[test]
    fn a_session_in_a_project_links_to_it_without_reading_the_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", ".git");
        let links = link(
            &[at(
                Agent::Codex,
                "s2",
                &a,
                &dir.path().join("missing.jsonl"),
            )],
            &e,
        );
        assert_eq!(links, vec![("s2".to_string(), vec![a])]);
    }

    #[test]
    fn antigravity_paths_are_decoded_before_use() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "pyproject.toml");
        let log = e
            .brain
            .join("g1")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        // Antigravity stores each argument as JSON text inside the JSON.
        let arg = serde_json::to_string(&a.join("main.py").to_string_lossy()).unwrap();
        let line =
            serde_json::json!({"tool_calls": [{"name": "read_file", "args": {"Path": arg}}]})
                .to_string();
        fs::write(&log, format!("{line}\n")).unwrap();
        let s = at(
            Agent::Antigravity,
            "g1",
            Path::new(""),
            &dir.path().join("g1.db"),
        );
        assert_eq!(link(&[s], &e), vec![("g1".to_string(), vec![a])]);
    }

    #[test]
    fn a_growing_antigravity_log_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "pyproject.toml");
        let b = project(dir.path(), "work/b", "go.mod");
        let log = e
            .brain
            .join("g2")
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let read = |p: PathBuf| {
            let arg = serde_json::to_string(&p.to_string_lossy()).unwrap();
            serde_json::json!({"tool_calls": [{"name": "read_file", "args": {"Path": arg}}]})
                .to_string()
        };
        fs::write(
            &log,
            format!(
                "{}
",
                read(a.join("main.py"))
            ),
        )
        .unwrap();
        let s = at(
            Agent::Antigravity,
            "g2",
            Path::new(""),
            &dir.path().join("g2.db"),
        );
        assert_eq!(
            link(std::slice::from_ref(&s), &e),
            vec![("g2".to_string(), vec![a.clone()])]
        );
        fs::write(
            &log,
            format!(
                "{}
{}
",
                read(a.join("main.py")),
                read(b.join("x.go"))
            ),
        )
        .unwrap();
        assert_eq!(link(&[s], &e), vec![("g2".to_string(), vec![a, b])]);
    }

    #[test]
    fn codex_apply_patch_paths_are_relative_to_the_turn_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "package.json");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("codex").join("c1.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let ctx =
            serde_json::json!({"type": "turn_context", "payload": {"cwd": parent}}).to_string();
        let call = serde_json::json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "apply_patch", "input": "*** Begin Patch
*** Add File: a/x.ts
+hi
*** End Patch"}}).to_string();
        fs::write(
            &transcript,
            format!(
                "{ctx}
{call}
"
            ),
        )
        .unwrap();
        let links = link(&[at(Agent::Codex, "c1", &parent, &transcript)], &e);
        assert_eq!(links, vec![("c1".to_string(), vec![a])]);
    }

    fn codex_call(kind: &str, name: &str, input: &str) -> String {
        serde_json::json!({"type": "response_item", "payload": {"type": kind, "name": name, "input": input}}).to_string()
    }

    fn js_string(p: &Path) -> String {
        p.to_string_lossy().replace('\\', "\\\\")
    }

    #[test]
    fn codex_exec_workdir_in_javascript_links_that_project() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "package.json");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("codex").join("c2.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let js = format!("const r = await tools.exec_command({{cmd:\"git status\",workdir:\"{}\",yield_time_ms:10000}}); text(r.output);", js_string(&a));
        fs::write(
            &transcript,
            format!("{}\n", codex_call("custom_tool_call", "exec", &js)),
        )
        .unwrap();
        let links = link(&[at(Agent::Codex, "c2", &parent, &transcript)], &e);
        assert_eq!(links, vec![("c2".to_string(), vec![a])]);
    }

    #[test]
    fn codex_exec_with_an_escaped_patch_header_links_the_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let b = project(dir.path(), "work/b", "Cargo.toml");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("codex").join("c3.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        // The newline inside the JS string is the two characters backslash and n.
        let js = r"tools.apply_patch(`*** Begin Patch\n*** Update File: b/src/x.rs\n@@\n-a\n+b\n*** End Patch`)";
        let ctx =
            serde_json::json!({"type": "turn_context", "payload": {"cwd": parent}}).to_string();
        fs::write(
            &transcript,
            format!("{ctx}\n{}\n", codex_call("custom_tool_call", "exec", js)),
        )
        .unwrap();
        let links = link(&[at(Agent::Codex, "c3", &parent, &transcript)], &e);
        assert_eq!(links, vec![("c3".to_string(), vec![b])]);
    }

    #[test]
    fn a_session_in_an_outer_project_also_links_a_nested_project_it_edited() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let outer = project(dir.path(), "work/repo", "package.json");
        let inner = project(dir.path(), "work/repo/src-tauri", "Cargo.toml");
        let transcript = dir.path().join("claude").join("s4.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = serde_json::json!({"cwd": outer, "message": {"content": [{"type": "tool_use", "name": "Edit", "input": {"file_path": inner.join("src").join("x.rs")}}]}}).to_string();
        fs::write(&transcript, format!("{line}\n")).unwrap();
        let links = link(&[at(Agent::Claude, "s4", &outer, &transcript)], &e);
        assert_eq!(links, vec![("s4".to_string(), vec![outer, inner])]);
    }

    #[test]
    fn a_verbatim_prefixed_cwd_still_matches_touched_paths() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let a = project(dir.path(), "work/a", "package.json");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("claude").join("s5.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = serde_json::json!({"cwd": parent, "message": {"content": [{"type": "tool_use", "input": {"file_path": a.join("x.ts")}}]}}).to_string();
        fs::write(&transcript, format!("{line}\n")).unwrap();
        let verbatim = PathBuf::from(format!(r"\\?\{}", parent.display()));
        let links = link(&[at(Agent::Claude, "s5", &verbatim, &transcript)], &e);
        assert_eq!(links, vec![("s5".to_string(), vec![a])]);
    }

    // Windows paths in the fixture.
    #[cfg(windows)]
    #[test]
    fn a_relative_workdir_climbing_out_links_the_same_project_as_its_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let app = project(dir.path(), "work/app", "package.json");
        let other = project(dir.path(), "work/other", "Cargo.toml");
        let parent = dir.path().join("work");
        fs::create_dir_all(dir.path().join("codex")).unwrap();
        let call = |workdir: &str| {
            let args = serde_json::json!({"cmd": "ls", "workdir": workdir}).to_string();
            serde_json::json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": args}}).to_string()
        };
        let ctx = serde_json::json!({"type": "turn_context", "payload": {"cwd": app}}).to_string();
        let relative = dir.path().join("codex").join("r1.jsonl");
        fs::write(&relative, format!("{ctx}\n{}\n", call(r"..\other"))).unwrap();
        let absolute = dir.path().join("codex").join("r2.jsonl");
        fs::write(&absolute, format!("{}\n", call(&other.to_string_lossy()))).unwrap();
        let links = link(
            &[
                at(Agent::Codex, "r1", &parent, &relative),
                at(Agent::Codex, "r2", &parent, &absolute),
            ],
            &e,
        );
        let keys: Vec<Vec<String>> = links
            .iter()
            .map(|(_, roots)| roots.iter().map(|r| norm(r)).collect())
            .collect();
        assert_eq!(keys, vec![vec![norm(&other)], vec![norm(&other)]]);
        assert!(links
            .iter()
            .all(|(_, roots)| roots[0].to_string_lossy() == lexical(&other).to_string_lossy()));
    }

    // Windows paths in the fixture.
    #[cfg(windows)]
    #[test]
    fn lexical_resolves_dots_without_climbing_past_the_root() {
        assert_eq!(
            lexical(Path::new(r"D:\w\app\..\other\.\x")),
            PathBuf::from(r"D:\w\other\x")
        );
        assert_eq!(lexical(Path::new(r"D:\..\w")), PathBuf::from(r"D:\w"));
    }

    #[test]
    fn an_antigravity_id_that_climbs_out_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let s = at(
            Agent::Antigravity,
            "..",
            Path::new(""),
            &dir.path().join("g.db"),
        );
        assert_eq!(source(&s, &e), PathBuf::new());
    }

    #[test]
    fn a_sibling_folder_sharing_a_prefix_is_not_inside_the_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        project(dir.path(), "work2/a", ".git");
        project(dir.path(), "work/z", ".git");
        let parent = dir.path().join("work");
        let transcript = dir.path().join("claude").join("s3.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = serde_json::json!({"cwd": parent, "message": {"content": [{"type": "tool_use", "input": {"file_path": dir.path().join("work2/a/x.rs")}}]}}).to_string();
        fs::write(
            &transcript,
            format!(
                "{line}
"
            ),
        )
        .unwrap();
        assert!(
            link(&[at(Agent::Claude, "s3", &parent, &transcript)], &e)[0]
                .1
                .is_empty()
        );
    }

    #[test]
    fn two_thousand_paths_in_same_folder_probe_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        let proj = project(dir.path(), "work/app", "Cargo.toml");
        let src = proj.join("src");
        fs::create_dir_all(&src).unwrap();

        let mut cache = HashMap::new();
        let mut probes = 0usize;
        for i in 0..2000 {
            let p = src.join(format!("file_{i}.rs"));
            let found = project_of_cached(&p, &e, &mut cache, Some(&mut probes));
            assert_eq!(found.as_deref(), Some(proj.as_path()));
        }
        assert_eq!(probes, 1);

        // A project directory whose name contains a dot (e.g. `work/my.app`) must still be found.
        let dotted = project(dir.path(), "work/my.app", "Cargo.toml");
        let found_dotted = project_of_cached(&dotted, &e, &mut cache, None);
        assert_eq!(found_dotted.as_deref(), Some(dotted.as_path()));
    }
}

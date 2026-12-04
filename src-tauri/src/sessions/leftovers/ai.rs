//! Asks the configured model about items the rules list. It sees names and sizes only, and
//! its answer can only hold an item back or explain it: whether something may be deleted is
//! the rules' call.

use super::model::{LeftoverItem, Scan};
use serde::{Deserialize, Serialize};

const MAX_ITEMS: usize = 40;
const MAX_NAMES: usize = 50;
const MAX_NOTE: usize = 60;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiVerdict {
    pub id: String,
    pub keep: bool,
    pub note: String,
}

fn first_names(paths: &[std::path::PathBuf]) -> Vec<String> {
    let mut names = Vec::new();
    for path in paths {
        if let Ok(entries) = std::fs::read_dir(path) {
            names.extend(
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
        }
        if names.len() >= MAX_NAMES {
            break;
        }
    }
    names.truncate(MAX_NAMES);
    names
}

/// The path's last-modified day as YYYY-MM-DD (UTC); `None` when it cannot be read.
fn modified_date(path: &str) -> Option<String> {
    let secs = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    // Civil-from-days (Howard Hinnant).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

type Asked<'a> = (
    &'a LeftoverItem,
    Vec<std::path::PathBuf>,
    String,
    Vec<String>,
);

pub fn prompt(items: &[Asked]) -> String {
    let rows: Vec<serde_json::Value> = items
        .iter()
        .map(|(item, paths, project, titles)| {
            serde_json::json!({
                "id": item.id,
                "rule": item.label,
                "path": item.path,
                "sizeMB": item.bytes / (1 << 20),
                "modified": modified_date(&item.path),
                "project": project,
                "sessions": titles,
                "names": first_names(paths),
            })
        })
        .collect();
    format!(
        "你是 Windows 开发机的磁盘空间顾问。下面是规则判断为可清理的项目（JSON），含路径、大小和修改时间。\
         其中构建产物、依赖和缓存都能重新生成；“旧发布版本”是旧的发布包，只作历史留存（规则保留最新 3 个），不能重新生成。\n\
         请只指出其中**不建议删除**的项（比如看起来是唯一的发布包、手工放进去的文件），并给一句理由；\
         看不出问题的项不要输出。也可以对规则认不出的目录给一句说明（keep 为 false）。\n\
         只输出一个 JSON 数组，不要其他文字：[{{\"id\":\"…\",\"keep\":true,\"note\":\"不超过 30 字\"}}]。\n\n{}",
        serde_json::to_string_pretty(&rows).unwrap_or_default()
    )
}

fn first_array(text: &str) -> Option<&str> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    (end > start).then(|| &text[start..=end])
}

pub fn parse_review(text: &str, asked: &[String]) -> Result<Vec<AiVerdict>, String> {
    let array = first_array(text).ok_or("E_AI_REPLY")?;
    let list: Vec<AiVerdict> = serde_json::from_str(array).map_err(|_| "E_AI_REPLY")?;
    Ok(list
        .into_iter()
        .filter(|v| asked.contains(&v.id))
        .filter(|v| v.keep || !v.note.trim().is_empty())
        .map(|mut v| {
            v.note = v.note.trim().chars().take(MAX_NOTE).collect();
            v
        })
        .collect())
}

/// The ids, looked up in the last scan; the largest first, at most forty.
pub fn review(scan: &Scan, ids: &[String]) -> Result<Vec<AiVerdict>, String> {
    let titles = |key: &String| -> Vec<String> {
        scan.report
            .sessions
            .iter()
            .filter(|s| s.shared.contains(key))
            .take(3)
            .map(|s| s.title.clone())
            .collect()
    };
    let mut asked: Vec<Asked> = Vec::new();
    for shared in &scan.report.shared {
        for item in shared.items.iter().filter(|i| ids.contains(&i.id)) {
            let paths = scan
                .operations
                .get(&item.id)
                .map(|o| o.paths.clone())
                .unwrap_or_default();
            asked.push((item, paths, shared.name.clone(), titles(&shared.key)));
        }
    }
    asked.sort_by_key(|a| std::cmp::Reverse(a.0.bytes));
    asked.truncate(MAX_ITEMS);
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let asked_ids: Vec<String> = asked.iter().map(|a| a.0.id.clone()).collect();
    let reply = crate::ai_config::complete(&prompt(&asked))?;
    parse_review(&reply, &asked_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_ids_and_empty_answers_are_dropped_and_notes_are_cut() {
        let asked = vec!["a".to_string(), "b".to_string()];
        let reply = format!(
            "好的：```json\n[{{\"id\":\"a\",\"keep\":true,\"note\":\"{}\"}},{{\"id\":\"zzz\",\"keep\":true,\"note\":\"x\"}},{{\"id\":\"b\",\"keep\":false,\"note\":\"\"}}]\n```",
            "很".repeat(100)
        );
        let verdicts = parse_review(&reply, &asked).unwrap();
        assert_eq!(verdicts.len(), 1);
        assert_eq!(verdicts[0].id, "a");
        assert!(verdicts[0].keep);
        assert_eq!(verdicts[0].note.chars().count(), MAX_NOTE);
    }

    #[test]
    fn a_reply_without_a_list_is_an_error() {
        assert_eq!(
            parse_review("看不出来", &["a".into()]).unwrap_err(),
            "E_AI_REPLY"
        );
    }

    #[test]
    fn the_prompt_carries_names_and_sizes_but_no_contents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("rel").join("v1")).unwrap();
        std::fs::write(dir.path().join("rel").join("secret.txt"), "TOP-SECRET").unwrap();
        let item = LeftoverItem {
            id: "k|Releases|rel".into(),
            kind: super::super::model::LeftoverKind::Releases,
            label: "旧发布版本 rel".into(),
            explain: String::new(),
            path: dir.path().join("rel").to_string_lossy().into_owned(),
            bytes: 5 << 20,
            files: 2,
            recommended: false,
            blocked: None,
        };
        let text = prompt(&[(
            &item,
            vec![dir.path().join("rel")],
            "datluma".into(),
            vec!["重构方案".into()],
        )]);
        assert!(text.contains("secret.txt") && text.contains("v1") && text.contains("datluma"));
        assert!(!text.contains("TOP-SECRET"));
        assert!(text.contains("旧发布版本") && text.contains("不能重新生成"));
        assert!(!text.contains("都能重新生成，"));
        let day = text
            .split("\"modified\": \"")
            .nth(1)
            .expect("modified date")
            .split('"')
            .next()
            .unwrap();
        assert!(
            day.len() == 10 && day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-',
            "{day}"
        );
        assert_eq!(modified_date("Z:/definitely/missing"), None);
    }
}

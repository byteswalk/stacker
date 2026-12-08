pub struct NoteRemote {
    pub name: String,
    /// `host/owner/repo` for HTTP(S) remotes, the URL as written otherwise.
    pub place: String,
    pub account: Option<String>,
}

/// GitHub account bound in the repository, for the gh part of the note.
pub struct NoteGh<'a> {
    pub account: &'a str,
    pub protocol: &'a str,
    pub host: &'a str,
}

/// Text to paste to an agent working in the repository. The gh form takes the token
/// from the repository's own credential binding, so gh needs no login of its own and
/// its active account never changes.
pub fn build(remotes: &[NoteRemote], gh: Option<NoteGh>) -> String {
    let mut text = String::from(
        "本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch 或 gh auth login。\n",
    );
    for remote in remotes {
        match &remote.account {
            Some(account) => text.push_str(&format!(
                "- {} → {}，账号 {account}\n",
                remote.name, remote.place
            )),
            None => text.push_str(&format!(
                "- {} → {}，未绑定，按这台机器的全局设置\n",
                remote.name, remote.place
            )),
        }
    }
    if let Some(NoteGh {
        account,
        protocol,
        host,
    }) = gh
    {
        text.push_str(&format!(
            "需要 gh 命令（Release、PR）时，在仓库目录里从 Git 取 {account} 的令牌，只给这一条命令用：\n"
        ));
        text.push_str(&format!(
            "  bash：GH_TOKEN=$(printf 'protocol={protocol}\\nhost={host}\\n\\n' | git credential fill | sed -n 's/^password=//p') gh release create ...\n"
        ));
        // Windows PowerShell puts a BOM before piped text; the first line soaks it up
        // and Git ignores keys it does not know.
        text.push_str(&format!(
            "  PowerShell：$env:GH_TOKEN = (\"ignore=1\",\"protocol={protocol}\",\"host={host}\",\"\" | git credential fill | Select-String '^password=(.+)').Matches[0].Groups[1].Value; gh release create ...; Remove-Item Env:GH_TOKEN\n"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remotes() -> Vec<NoteRemote> {
        vec![
            NoteRemote {
                name: "gitee".into(),
                place: "gitee.com/shaxiong/stacker".into(),
                account: Some("shaxiong".into()),
            },
            NoteRemote {
                name: "origin".into(),
                place: "github.com/byteswalk/stacker".into(),
                account: Some("byteswalk".into()),
            },
            NoteRemote {
                name: "backup".into(),
                place: "git@host:x.git".into(),
                account: None,
            },
        ]
    }

    #[test]
    fn the_note_lists_remotes_and_the_gh_form() {
        let gh = NoteGh {
            account: "byteswalk",
            protocol: "https",
            host: "github.com",
        };
        let text = build(&remotes(), Some(gh));
        assert_eq!(
            text,
            "本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch 或 gh auth login。\n\
             - gitee → gitee.com/shaxiong/stacker，账号 shaxiong\n\
             - origin → github.com/byteswalk/stacker，账号 byteswalk\n\
             - backup → git@host:x.git，未绑定，按这台机器的全局设置\n\
             需要 gh 命令（Release、PR）时，在仓库目录里从 Git 取 byteswalk 的令牌，只给这一条命令用：\n\
             \x20 bash：GH_TOKEN=$(printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill | sed -n 's/^password=//p') gh release create ...\n\
             \x20 PowerShell：$env:GH_TOKEN = (\"ignore=1\",\"protocol=https\",\"host=github.com\",\"\" | git credential fill | Select-String '^password=(.+)').Matches[0].Groups[1].Value; gh release create ...; Remove-Item Env:GH_TOKEN\n"
        );
    }

    #[test]
    fn without_a_github_binding_the_gh_part_is_left_out() {
        let text = build(&remotes(), None);
        assert!(!text.contains("GH_TOKEN"), "{text}");
        assert!(text.ends_with("未绑定，按这台机器的全局设置\n"), "{text}");
    }
}

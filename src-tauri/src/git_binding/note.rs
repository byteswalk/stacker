pub struct NoteRemote {
    pub name: String,
    /// `host/owner/repo` for HTTP(S) remotes, the URL as written otherwise.
    pub place: String,
    pub account: Option<String>,
}

/// Text to paste to an agent working in the repository. `gh_account` is a GitHub account
/// gh is signed in to, so `gh auth token --user` can lend its token without switching.
pub fn build(remotes: &[NoteRemote], gh_account: Option<&str>) -> String {
    let mut text = String::from(
        "本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch。\n",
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
    if let Some(account) = gh_account {
        text.push_str(&format!(
            "需要 gh 命令（Release、PR）时，用 {account} 的令牌临时执行，不切换活动账号：\n"
        ));
        text.push_str(&format!(
            "  bash：GH_TOKEN=$(gh auth token --user {account}) gh release create ...\n"
        ));
        text.push_str(&format!(
            "  PowerShell：$env:GH_TOKEN = gh auth token --user {account}; gh release create ...; Remove-Item Env:GH_TOKEN\n"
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
        let text = build(&remotes(), Some("byteswalk"));
        assert_eq!(
            text,
            "本仓库的 Git 账号已由 Stacker 绑定，直接 git push 即可，不要执行 gh auth switch。\n\
             - gitee → gitee.com/shaxiong/stacker，账号 shaxiong\n\
             - origin → github.com/byteswalk/stacker，账号 byteswalk\n\
             - backup → git@host:x.git，未绑定，按这台机器的全局设置\n\
             需要 gh 命令（Release、PR）时，用 byteswalk 的令牌临时执行，不切换活动账号：\n\
             \x20 bash：GH_TOKEN=$(gh auth token --user byteswalk) gh release create ...\n\
             \x20 PowerShell：$env:GH_TOKEN = gh auth token --user byteswalk; gh release create ...; Remove-Item Env:GH_TOKEN\n"
        );
    }

    #[test]
    fn without_a_gh_account_the_gh_part_is_left_out() {
        let text = build(&remotes(), None);
        assert!(!text.contains("gh auth token"), "{text}");
        assert!(text.ends_with("未绑定，按这台机器的全局设置\n"), "{text}");
    }
}

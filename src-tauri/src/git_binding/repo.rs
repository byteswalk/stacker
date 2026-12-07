use serde::Serialize;

/// The credential helper a binding names: Git Credential Manager on Windows, the keychain
/// helper on a Mac — the same stores `credential_args` in git.rs reads and writes.
pub const HELPER: &str = if cfg!(windows) {
    "manager"
} else {
    "osxkeychain"
};

pub fn section(protocol: &str, host: &str) -> String {
    format!("credential.{protocol}://{host}")
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct RemoteUrl {
    pub protocol: String,
    /// A user name written into the URL; Git uses it before any configured one.
    pub user: Option<String>,
    /// Lower-case host, with the port if the URL has one.
    pub host: String,
    /// `owner/repo`, without `.git`.
    pub path: String,
}

/// Only HTTP(S) remotes go through credential helpers; SSH and local paths return None.
pub fn parse_remote(url: &str) -> Option<RemoteUrl> {
    let (protocol, rest) = url.trim().split_once("://")?;
    let protocol = protocol.to_ascii_lowercase();
    if protocol != "https" && protocol != "http" {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    let (user, host) = match authority.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split(':').next().unwrap_or_default();
            ((!user.is_empty()).then(|| user.to_string()), host)
        }
        None => (None, authority),
    };
    if host.is_empty() {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).to_string();
    Some(RemoteUrl {
        protocol,
        user,
        host: host.to_ascii_lowercase(),
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_remotes_split_into_host_and_repository() {
        assert_eq!(
            parse_remote("https://github.com/byteswalk/stacker.git"),
            Some(RemoteUrl {
                protocol: "https".into(),
                user: None,
                host: "github.com".into(),
                path: "byteswalk/stacker".into()
            })
        );
        assert_eq!(
            parse_remote("https://shaxiong@Gitee.com/shaxiong/stacker"),
            Some(RemoteUrl {
                protocol: "https".into(),
                user: Some("shaxiong".into()),
                host: "gitee.com".into(),
                path: "shaxiong/stacker".into()
            })
        );
        assert_eq!(
            parse_remote("http://me:secret@git.local:8080/team/app.git/"),
            Some(RemoteUrl {
                protocol: "http".into(),
                user: Some("me".into()),
                host: "git.local:8080".into(),
                path: "team/app".into()
            })
        );
    }

    #[test]
    fn ssh_and_local_remotes_are_not_bindable() {
        assert_eq!(parse_remote("git@github.com:byteswalk/stacker.git"), None);
        assert_eq!(parse_remote("ssh://git@github.com/byteswalk/stacker.git"), None);
        assert_eq!(parse_remote("D:/backup/stacker.git"), None);
    }

    #[test]
    fn the_credential_section_names_protocol_and_host() {
        assert_eq!(section("https", "github.com"), "credential.https://github.com");
    }
}

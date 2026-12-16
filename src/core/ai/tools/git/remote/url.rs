//! The URL of `origin` that the network step may use.

use crate::core::ai::memory::redact::redact;
use crate::core::ai::sanitize::is_format;
use crate::core::ai::tools::hint::{Cond, Fix, Hint};

/// The longest URL, in bytes.
const MAX_URL_BYTES: usize = 512;
/// Name suffixes of this machine and its network: an sshd there would run
/// the hooks of a repo a worker planted, as the user.
const LOCAL_SUFFIXES: [&str; 10] = [
    ".localhost",
    ".local",
    ".internal",
    ".localdomain",
    ".home.arpa",
    ".lan",
    ".home",
    ".corp",
    ".intranet",
    ".test",
];

/// How the URL reaches the host.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scheme {
    Https,
    Ssh,
    Scp,
}

/// Why a URL was refused. Content-free: it never repeats the URL.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UrlError {
    /// Not an accepted form, or an unsafe character.
    Refused,
    /// A host name with no dot: it resolves through the local search domain.
    NoDot,
    /// `localhost` and the local-network suffixes.
    LocalName,
    /// An IP address in any written form, or an IPv6 literal.
    IpLiteral,
}

impl UrlError {
    /// The text sent back to the model.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Refused => "the origin URL is not an https or ssh URL with a plain host",
            Self::NoDot => "the origin host has no dot: use a full public host name",
            Self::LocalName => "the origin host is a local name (localhost, .local, .internal ...)",
            Self::IpLiteral => "the origin host is an IP address: use a host name",
        }
    }

    /// The refusal as a hint, for the user: only they can change the URL.
    pub fn hint(self) -> Hint {
        let fix = "set origin to a plain https or ssh URL with a public host name and no user name or token in it";
        Hint::new(Cond::OriginUrlAllowed, self.reason(), Fix::User(fix.into()))
    }
}

/// A URL that passed [`check_url`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RemoteUrl {
    raw: String,
    scheme: Scheme,
    user: Option<String>,
    name: String,
    port: Option<String>,
    path: String,
}

impl RemoteUrl {
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// `host` or `host:port`, as the question shows it first.
    pub fn host(&self) -> String {
        match &self.port {
            Some(port) => format!("{}:{port}", self.name),
            None => self.name.clone(),
        }
    }

    /// The host name alone, without the port.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> Option<&str> {
        self.port.as_deref()
    }

    /// `user@host` or `host`, the destination argument of ssh.
    pub fn ssh_target(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.name),
            None => self.name.clone(),
        }
    }

    /// The command that makes ssh ask about this host once, by hand: with the
    /// user and the port the URL names.
    pub fn ssh_hint(&self) -> String {
        let port = self
            .port
            .as_ref()
            .map(|p| format!(" -p {p}"))
            .unwrap_or_default();
        let user = self
            .user
            .as_ref()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        format!("ssh{port} -T {user}{}", self.name)
    }

    /// The host and the path, without the scheme or any user name.
    pub fn shown(&self) -> String {
        format!("{}/{}", self.host(), self.path.trim_start_matches('/'))
    }
}

/// The parts of a URL, once split.
struct Parts {
    user: Option<String>,
    name: String,
    port: Option<String>,
    path: String,
}

/// Checks a URL read from the repository config or from `get-url`: `https://`
/// with no user name at all, `ssh://[user@]host[:port]/path` or the scp form
/// `[user@]host:path`. The host is a public DNS name: no IP in any form, no
/// name without a dot, no local name. Anything that `redact` would change is
/// refused.
pub fn check_url(raw: &str) -> Result<RemoteUrl, UrlError> {
    let plain =
        |c: char| !c.is_control() && !c.is_whitespace() && !is_format(c) && !"\"'\\?#%".contains(c);
    let ok = !raw.is_empty()
        && raw.len() <= MAX_URL_BYTES
        && !raw.starts_with('-')
        && !raw.contains("::")
        && raw.chars().all(plain)
        && redact(raw).text == raw;
    if !ok {
        return Err(UrlError::Refused);
    }
    let (scheme, parts) = match raw.split_once("://") {
        Some(("https", rest)) => (Scheme::Https, split_url(rest, false)?),
        Some(("ssh", rest)) => (Scheme::Ssh, split_url(rest, true)?),
        Some(_) => return Err(UrlError::Refused),
        None => (Scheme::Scp, split_scp(raw)?),
    };
    Ok(RemoteUrl {
        raw: raw.to_owned(),
        scheme,
        user: parts.user,
        name: parts.name,
        port: parts.port,
        path: parts.path,
    })
}

/// `[user@]host[:port]/path` of a scheme URL.
fn split_url(rest: &str, user_ok: bool) -> Result<Parts, UrlError> {
    let slash = rest.find('/').ok_or(UrlError::Refused)?;
    let (authority, path) = rest.split_at(slash);
    let (user, hostport) = match authority.split_once('@') {
        Some((user, host)) if user_ok && user_ok_name(user) => (Some(user), host),
        Some(_) => return Err(UrlError::Refused),
        None => (None, authority),
    };
    let (name, port) = host_port(hostport)?;
    if !path_ok(path) || path.len() < 2 {
        return Err(UrlError::Refused);
    }
    Ok(Parts {
        user: user.map(str::to_owned),
        name,
        port,
        path: path.to_owned(),
    })
}

/// `[user@]host:path`.
fn split_scp(raw: &str) -> Result<Parts, UrlError> {
    let (user, rest) = match raw.split_once('@') {
        Some((user, rest)) if user_ok_name(user) => (Some(user), rest),
        Some(_) => return Err(UrlError::Refused),
        None => (None, raw),
    };
    let colon = if rest.starts_with('[') {
        rest.find("]:").ok_or(UrlError::Refused)? + 1
    } else {
        rest.find(':').ok_or(UrlError::Refused)?
    };
    let (host, path) = (&rest[..colon], &rest[colon + 1..]);
    host_ok(host)?;
    if path.is_empty() || !path_ok(path) {
        return Err(UrlError::Refused);
    }
    Ok(Parts {
        user: user.map(str::to_owned),
        name: host.to_owned(),
        port: None,
        path: path.to_owned(),
    })
}

fn user_ok_name(user: &str) -> bool {
    !user.is_empty()
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// A public DNS name: letters, digits, `-` and dots, never starting with `-`
/// or `.`. The numeric rule is the standard one: a last label of digits or
/// `0x` hex reads as an address (`127.1`, `2130706433`, `0x7f.1`), which
/// covers link-local and metadata addresses too. A name is judged without
/// its trailing dot, which is then refused.
pub fn host_ok(host: &str) -> Result<(), UrlError> {
    if host.starts_with('[') {
        return Err(if host.ends_with(']') {
            UrlError::IpLiteral
        } else {
            UrlError::Refused
        });
    }
    let chars = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    if host.is_empty() || host.starts_with(['-', '.']) || !chars {
        return Err(UrlError::Refused);
    }
    let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let last = name.rsplit('.').next().unwrap_or("");
    let hex = last
        .strip_prefix("0x")
        .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    if hex || (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit())) {
        return Err(UrlError::IpLiteral);
    }
    let dotted = format!(".{name}");
    if LOCAL_SUFFIXES.iter().any(|s| dotted.ends_with(s)) {
        return Err(UrlError::LocalName);
    }
    if !name.contains('.') {
        return Err(UrlError::NoDot);
    }
    if host.ends_with('.') || host.contains("..") {
        return Err(UrlError::Refused);
    }
    Ok(())
}

/// `host` or `host:port`, the port 1 to 65535.
fn host_port(text: &str) -> Result<(String, Option<String>), UrlError> {
    let (host, port) = match text.rfind(':') {
        Some(at) if !text[at..].contains(']') => (&text[..at], Some(&text[at + 1..])),
        _ => (text, None),
    };
    host_ok(host)?;
    let valid = |p: &str| {
        p.len() <= 5
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n))
    };
    match port {
        Some(p) if !valid(p) => Err(UrlError::Refused),
        _ => Ok((host.to_owned(), port.map(str::to_owned))),
    }
}

/// Path characters `A-Za-z0-9._~/+@-`, not starting with `-`.
fn path_ok(path: &str) -> bool {
    !path.starts_with('-')
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._~/+@-".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(raw: &str) -> RemoteUrl {
        check_url(raw).unwrap_or_else(|e| panic!("{raw:?} refused: {e:?}"))
    }

    fn refused(raw: &str) {
        assert_eq!(check_url(raw), Err(UrlError::Refused), "{raw:?}");
    }

    // Spec (git-remote, URL policy): the three accepted forms.
    #[test]
    fn accepts_https_ssh_scp() {
        let https = ok("https://example.com/o/r.git");
        assert_eq!(https.scheme(), Scheme::Https);
        assert_eq!(https.host(), "example.com");
        assert_eq!(https.shown(), "example.com/o/r.git");
        let ssh = ok("ssh://git@example.com:2222/o/r.git");
        assert_eq!(ssh.scheme(), Scheme::Ssh);
        assert_eq!(ssh.host(), "example.com:2222");
        assert_eq!(ssh.shown(), "example.com:2222/o/r.git");
        let scp = ok("git@example.com:o/r.git");
        assert_eq!(scp.scheme(), Scheme::Scp);
        assert_eq!(scp.host(), "example.com");
        assert_eq!(scp.shown(), "example.com/o/r.git");
        assert_eq!(scp.as_str(), "git@example.com:o/r.git");
        assert_eq!(ok("https://example.com:8443/r").host(), "example.com:8443");
    }

    #[test]
    fn refuses_ext_fd_dash_o_http_git_file_abs_rel_empty_newline() {
        for raw in [
            "http://h/r",
            "git://h/r",
            "file:///x",
            "ext::sh -c id",
            "fd::3",
            "-oProxyCommand=id",
            "ssh://-oProxyCommand=id@h/r",
            "-u@h:r",
            "/abs/path",
            "../rel",
            "",
            "https://example.com/r\n",
            "h.example.com:-r",
            "https://-h/r",
            "https://h.example.com:99999/r",
            "https://h.example.com",
        ] {
            refused(raw);
        }
    }

    // A token is often stored as the user name: https takes no userinfo.
    #[test]
    fn https_userinfo_refused() {
        refused("https://user:AAAAAAAA@example.com/o/r.git");
        refused("https://AAAAAAAAAAAAAAAA@example.com/o/r.git");
        ok("ssh://user@example.com/o/r.git");
    }

    #[test]
    fn refuses_hash_query_percent_quote_backslash_format_chars() {
        for raw in [
            "https://h/r#x",
            "https://h/r?x=1",
            "https://h/r%2e",
            "https://h/\"r",
            "https://h/'r",
            "https://h/a\\b",
            "https://h/a\u{202e}b",
            "https://h/a\u{200b}b",
            "https://h/a b",
            "https://h/a\tb",
        ] {
            refused(raw);
        }
    }

    #[test]
    fn redact_changes_url_refused() {
        let token = format!("sk-{}", "A".repeat(30));
        let raw = format!("https://example.com/{token}");
        assert_ne!(crate::core::ai::memory::redact::redact(&raw).text, raw);
        refused(&raw);
        ok("https://example.com/sk-learn");
    }

    #[test]
    fn caps_512() {
        let path = |n: usize| {
            format!(
                "https://h.example.com/{}",
                "a".repeat(n - "https://h.example.com/".len())
            )
        };
        assert!(check_url(&path(512)).is_ok());
        refused(&path(513));
    }

    fn code(raw: &str) -> UrlError {
        check_url(raw).expect_err(raw)
    }

    // Review C1: a local or numeric host reaches a local sshd, which would
    // run the hooks of a worker-planted repo as the user.
    #[test]
    fn refuses_local_and_numeric_hosts_with_their_own_codes() {
        let ssh = |host: &str| format!("ssh://git@{host}/o/r.git");
        for host in [
            "localhost",
            "LOCALHOST",
            "localhost.",
            "app.localhost",
            "printer.local",
            "db.internal",
            "box.localdomain",
            "router.home.arpa",
            "home.arpa",
            "nas.lan",
            "pc.home",
            "git.corp",
            "wiki.intranet",
            "ci.test",
        ] {
            assert_eq!(code(&ssh(host)), UrlError::LocalName, "{host}");
        }
        for host in ["myhost", "box", "gitserver"] {
            assert_eq!(code(&ssh(host)), UrlError::NoDot, "{host}");
        }
        for host in [
            "127.0.0.1",
            "127.1",
            "2130706433",
            "0x7f000001",
            "0x7f.0.0.1",
            "0177.0.0.1",
            "169.254.169.254",
            "10.0.0.5",
            "8.8.8.8",
            "1.2.3.0x4",
            "[2001:db8:0:0:0:0:0:1]",
            "[fe80:0:0:0:0:0:0:1]",
            "[0:0:0:0:0:0:0:1]",
        ] {
            assert_eq!(code(&ssh(host)), UrlError::IpLiteral, "{host}");
        }
        for raw in [
            "git@localhost:o/r.git",
            "git@127.0.0.1:o/r.git",
            "git@box:o/r.git",
            "git@[::1]:o/r.git",
            "https://localhost/r",
            "https://127.0.0.1/r",
            "https://box/r",
            "ssh://h..example.com/r",
            "https://[::ffff:127.0.0.1]/r",
            "https://example.com./r",
        ] {
            assert!(check_url(raw).is_err(), "{raw}");
        }
        for raw in [
            "https://github.com/o/r.git",
            "ssh://git@gitlab.example.co.uk:2222/o/r.git",
            "git@git.sr.ht:~o/r",
            "https://a-b.example.com/r",
            "ssh://git@internal.example.com/r",
            "https://localhost.example.com/r",
            "https://x.local.example.com/r",
        ] {
            assert!(check_url(raw).is_ok(), "{raw}");
        }
        for code in [
            UrlError::NoDot,
            UrlError::LocalName,
            UrlError::IpLiteral,
            UrlError::Refused,
        ] {
            assert!(!code.reason().is_empty());
        }
    }

    // Review W4: the hint runs ssh as the URL would, user and port included.
    #[test]
    fn ssh_hint_has_user_and_port() {
        assert_eq!(
            ok("ssh://git@example.com:2222/o/r.git").ssh_hint(),
            "ssh -p 2222 -T git@example.com"
        );
        assert_eq!(
            ok("git@example.com:o/r.git").ssh_hint(),
            "ssh -T git@example.com"
        );
        assert_eq!(
            ok("ssh://example.com/o/r.git").ssh_hint(),
            "ssh -T example.com"
        );
        assert_eq!(
            ok("https://example.com/o/r.git").ssh_hint(),
            "ssh -T example.com"
        );
    }
}

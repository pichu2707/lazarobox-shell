//! The URL of `origin` that the network step may use.

use crate::core::ai::memory::redact::redact;
use crate::core::ai::sanitize::is_format;

/// The longest URL, in bytes.
const MAX_URL_BYTES: usize = 512;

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
    Refused,
}

/// A URL that passed [`check_url`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RemoteUrl {
    raw: String,
    scheme: Scheme,
    host: String,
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
        self.host.clone()
    }

    /// The host and the path, without the scheme or any user name.
    pub fn shown(&self) -> String {
        format!("{}/{}", self.host, self.path.trim_start_matches('/'))
    }
}

/// Checks a URL read from the repository config or from `get-url`: `https://`
/// with no user name at all, `ssh://[user@]host[:port]/path` or the scp form
/// `[user@]host:path`. Anything else, and anything that `redact` would change,
/// is refused.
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
    let (scheme, host, path) = match raw.split_once("://") {
        Some(("https", rest)) => split_url(rest, false).map(|(h, p)| (Scheme::Https, h, p)),
        Some(("ssh", rest)) => split_url(rest, true).map(|(h, p)| (Scheme::Ssh, h, p)),
        Some(_) => None,
        None => split_scp(raw).map(|(h, p)| (Scheme::Scp, h, p)),
    }
    .ok_or(UrlError::Refused)?;
    Ok(RemoteUrl {
        raw: raw.to_owned(),
        scheme,
        host,
        path,
    })
}

/// `[user@]host[:port]/path` of a scheme URL: the host with its port, and the
/// path with its leading `/`.
fn split_url(rest: &str, user_ok: bool) -> Option<(String, String)> {
    let slash = rest.find('/')?;
    let (authority, path) = rest.split_at(slash);
    let host = match authority.split_once('@') {
        Some((user, host)) if user_ok && user_ok_name(user) => host,
        Some(_) => return None,
        None => authority,
    };
    (host_port_ok(host) && path_ok(path) && path.len() > 1)
        .then(|| (host.to_owned(), path.to_owned()))
}

/// `[user@]host:path`: the host and the path.
fn split_scp(raw: &str) -> Option<(String, String)> {
    let rest = match raw.split_once('@') {
        Some((user, rest)) if user_ok_name(user) => rest,
        Some(_) => return None,
        None => raw,
    };
    let colon = if rest.starts_with('[') {
        rest.find("]:")? + 1
    } else {
        rest.find(':')?
    };
    let (host, path) = (&rest[..colon], &rest[colon + 1..]);
    (host_ok(host) && !path.is_empty() && path_ok(path)).then(|| (host.to_owned(), path.to_owned()))
}

fn user_ok_name(user: &str) -> bool {
    !user.is_empty()
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// A DNS name (never starting with `-` or `.`) or a bracketed IPv6 address.
fn host_ok(host: &str) -> bool {
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !v6.is_empty()
            && v6
                .chars()
                .all(|c| c.is_ascii_hexdigit() || ".:".contains(c));
    }
    !host.is_empty()
        && !host.starts_with(['-', '.'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
}

/// `host` or `host:port`, the port 1 to 65535.
fn host_port_ok(text: &str) -> bool {
    let split = match text.rfind(':') {
        Some(at) if !text[at..].contains(']') => Some(at),
        _ => None,
    };
    let Some(at) = split else {
        return host_ok(text);
    };
    let port = &text[at + 1..];
    host_ok(&text[..at])
        && !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p))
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
        assert_eq!(
            ok("https://[2001:db8:0:0:0:0:0:1]:8443/r").host(),
            "[2001:db8:0:0:0:0:0:1]:8443"
        );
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
            "h:-r",
            "https://-h/r",
            "https://h:99999/r",
            "https://h",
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
        let path = |n: usize| format!("https://h/{}", "a".repeat(n - "https://h/".len()));
        assert!(check_url(&path(512)).is_ok());
        refused(&path(513));
    }
}

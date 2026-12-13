//! The D-Bus session bus address of the network step (#1063): which places it
//! names, or why it cannot be judged. Pure: no file system access.
//!
//! The syntax is `transport:key=value,key=value;transport:...` (D-Bus
//! specification, "Server Addresses"). A client tries the alternatives in
//! order and falls through to the next when one fails, so every one is parsed.
//! Values are percent-escaped (`%XX`). The parser fails closed: anything it
//! does not know could name a place, so it is refused, never guessed.

/// Why an address cannot be judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbusFault {
    /// No address, or an empty alternative (`a;;b`, a trailing `;`).
    Empty,
    /// An alternative without `transport:`, a key without `=`, or no keys.
    Malformed(String),
    /// A `%` not followed by two hex digits, or a value that is not text.
    Escape(String),
    /// Any transport but `unix`: it runs a program, finds its socket by other
    /// means or names an endpoint that is not a file (`unixexec`, `launchd`,
    /// `systemd`, `autolaunch`, `tcp`, `nonce-tcp`, or an unknown one).
    Transport(String),
    /// A key that could name a place and is not known: transport and key.
    Key(String, String),
    /// `abstract=`: a socket with no path to judge.
    Abstract,
    /// `runtime=yes` with no absolute `XDG_RUNTIME_DIR` to resolve it.
    Runtime,
    /// A path-like value that is not absolute.
    Relative(String),
}

/// Every path an address may connect through, decoded. `runtime` is the
/// `XDG_RUNTIME_DIR` of the same environment. The caller judges each path.
pub fn dbus_paths(address: &str, runtime: Option<&str>) -> Result<Vec<String>, DbusFault> {
    if address.trim().is_empty() {
        return Err(DbusFault::Empty);
    }
    let mut paths = Vec::new();
    for alt in address.split(';') {
        if alt.trim().is_empty() {
            return Err(DbusFault::Empty);
        }
        alternative(alt, runtime, &mut paths)?;
    }
    Ok(paths)
}

fn alternative(alt: &str, runtime: Option<&str>, paths: &mut Vec<String>) -> Result<(), DbusFault> {
    let (transport, rest) = alt
        .split_once(':')
        .ok_or_else(|| DbusFault::Malformed(alt.to_owned()))?;
    // Only `unix` is accepted: a real session bus is a unix socket, and its
    // path is judged. `tcp` and `nonce-tcp` name an endpoint, not a file, so
    // it cannot be judged by path, and a rogue server on localhost could pose
    // as the Secret Service. `unixexec` runs a program, `launchd` and
    // `autolaunch` search for a socket, `systemd` is socket activation: none
    // can be judged either.
    let keys: &[&str] = match transport {
        "unix" => &["path", "dir", "tmpdir", "runtime", "abstract", "guid"],
        other => return Err(DbusFault::Transport(other.to_owned())),
    };
    if rest.is_empty() {
        return Err(DbusFault::Malformed(alt.to_owned()));
    }
    for pair in rest.split(',') {
        let (key, raw) = pair
            .split_once('=')
            .ok_or_else(|| DbusFault::Malformed(pair.to_owned()))?;
        let value = unescape(raw)?;
        if !keys.contains(&key) {
            return Err(DbusFault::Key(transport.to_owned(), key.to_owned()));
        }
        match key {
            "path" | "dir" | "tmpdir" => {
                if !value.starts_with('/') {
                    return Err(DbusFault::Relative(value));
                }
                paths.push(value);
            }
            "abstract" => return Err(DbusFault::Abstract),
            "runtime" if value == "yes" => match runtime.filter(|r| r.starts_with('/')) {
                Some(dir) => paths.push(format!("{}/bus", dir.trim_end_matches('/'))),
                None => return Err(DbusFault::Runtime),
            },
            "runtime" => return Err(DbusFault::Key(transport.to_owned(), pair.to_owned())),
            _ => {}
        }
    }
    Ok(())
}

/// `%XX` decoded; refuses a bad escape, a NUL or bytes that are not UTF-8.
fn unescape(raw: &str) -> Result<String, DbusFault> {
    let bad = || DbusFault::Escape(raw.to_owned());
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).ok_or_else(bad)?;
            let hex = std::str::from_utf8(hex).map_err(|_| bad())?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad());
            }
            out.push(u8::from_str_radix(hex, 16).map_err(|_| bad())?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return Err(bad());
    }
    String::from_utf8(out).map_err(|_| bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(a: &str) -> Result<Vec<String>, DbusFault> {
        dbus_paths(a, Some("/run/user/1000"))
    }

    #[test]
    fn every_alternative_is_parsed() {
        assert_eq!(
            paths("unix:path=/a/bus;unix:path=/b/bus,guid=AA;unix:dir=/c;unix:tmpdir=/d"),
            Ok(vec![
                "/a/bus".into(),
                "/b/bus".into(),
                "/c".into(),
                "/d".into()
            ])
        );
    }

    #[test]
    fn duplicate_keys_are_all_collected_and_a_decoded_semicolon_is_one_path() {
        assert_eq!(
            paths("unix:path=/a,path=/b"),
            Ok(vec!["/a".into(), "/b".into()])
        );
        assert_eq!(paths("unix:path=/a%3bb"), Ok(vec!["/a;b".into()]));
    }

    #[test]
    fn values_are_decoded() {
        assert_eq!(paths("unix:path=%2fa%2Fb%20c"), Ok(vec!["/a/b c".into()]));
    }

    #[test]
    fn runtime_yes_is_the_runtime_dir_bus() {
        assert_eq!(
            paths("unix:runtime=yes"),
            Ok(vec!["/run/user/1000/bus".into()])
        );
        assert_eq!(
            dbus_paths("unix:runtime=yes", None),
            Err(DbusFault::Runtime)
        );
        assert_eq!(
            dbus_paths("unix:runtime=yes", Some("rel")),
            Err(DbusFault::Runtime)
        );
        assert!(matches!(paths("unix:runtime=no"), Err(DbusFault::Key(..))));
    }

    #[test]
    fn what_cannot_be_judged_is_refused() {
        assert_eq!(
            paths("abstract=/x"),
            Err(DbusFault::Malformed("abstract=/x".into()))
        );
        assert_eq!(paths("unix:abstract=/x"), Err(DbusFault::Abstract));
        assert_eq!(
            paths("unix:path=/a;unix:abstract=/x"),
            Err(DbusFault::Abstract)
        );
        for t in [
            "unixexec",
            "launchd",
            "systemd",
            "autolaunch",
            "tcp",
            "nonce-tcp",
            "Unix",
            "weird",
        ] {
            assert_eq!(
                paths(&format!("{t}:path=/x")),
                Err(DbusFault::Transport(t.into()))
            );
        }
        assert!(matches!(paths("unix:color=red"), Err(DbusFault::Key(..))));
        assert!(matches!(paths("unix:PATH=/a"), Err(DbusFault::Key(..))));
        assert!(matches!(
            paths("unix:path=/a,"),
            Err(DbusFault::Malformed(_))
        ));
        assert!(matches!(paths("unix:path"), Err(DbusFault::Malformed(_))));
        assert!(matches!(paths("unix:"), Err(DbusFault::Malformed(_))));
        assert!(matches!(
            paths("unix:path=rel"),
            Err(DbusFault::Relative(_))
        ));
    }

    #[test]
    fn bad_escaping_and_empty_addresses_are_refused() {
        for a in [
            "unix:path=/a%",
            "unix:path=/a%2",
            "unix:path=/a%zz",
            "unix:path=/a%00",
            "unix:path=/a%ff",
        ] {
            assert!(matches!(paths(a), Err(DbusFault::Escape(_))), "{a}");
        }
        for a in [
            "",
            "  ",
            "unix:path=/a;",
            ";unix:path=/a",
            "unix:path=/a;;unix:path=/b",
        ] {
            assert_eq!(paths(a), Err(DbusFault::Empty), "{a:?}");
        }
    }
}

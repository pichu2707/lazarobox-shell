//! The environment of the network step: rebuilt from an allowlist, never
//! inherited. It is the only unjailed git, so nothing else gets through.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::nearest_real;

/// Names copied from the parent when it sets them. The Secret Service ones
/// stay because `gh` and `git-credential-libsecret` need them; the helper is
/// the user's own and a worker cannot write it (the origin check covers that).
pub const NET_PASSED: [&str; 14] = [
    "HOME",
    "USER",
    "XDG_CONFIG_HOME",
    "SSH_AUTH_SOCK",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Names set to these values whatever the parent holds: stable messages, no
/// prompt, no askpass program, no GUI. `GIT_ASKPASS` empty skips
/// `core.askPass` and `SSH_ASKPASS`.
pub const NET_FIXED: [(&str, &str); 5] = [
    ("LC_ALL", "C"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
    ("GCM_INTERACTIVE", "never"),
];

const SSH_COMMAND: &str = "GIT_SSH_COMMAND";
/// The options after the ssh program: no prompt, a known host only, no
/// forwarding (the agent never reaches a host a config rewrote), no shared
/// connection, no DNS host keys, a timeout. `IdentitiesOnly` is left out on
/// purpose: it would stop agent-only keys, which cost more than the identities
/// a host the user approved could see.
const SSH_OPTIONS: &str = "-o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no \
    -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes \
    -o PermitLocalCommand=no -o ConnectTimeout=15 -o ControlMaster=no -o ControlPath=none \
    -o VerifyHostKeyDNS=no";
/// Added last, on an ssh that knows it (OpenSSH 8.5): no known-hosts program.
const KNOWN_HOSTS_COMMAND: &str = " -o KnownHostsCommand=none";
/// Added last: whatever the config says, the connection has no proxy. The
/// vetting refuses a config that asks for one; this is the second wall.
const NO_PROXY: &str = " -o ProxyCommand=none -o ProxyJump=none";
/// Values that name a file or a socket: they must be absolute.
const ABSOLUTE: [&str; 6] = [
    "HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
];

/// The ssh program and what it supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ssh<'a> {
    pub path: &'a Path,
    /// `KnownHostsCommand` needs OpenSSH 8.5; on an older ssh only that
    /// option is left out, no other one.
    pub known_hosts_command: bool,
    /// The one config file ssh reads (`-F`), already vetted by the caller;
    /// `None` reads `/dev/null`. With `-F` ssh ignores `/etc/ssh/ssh_config`
    /// (ssh(1)), so the system config is not read either way, and with `None`
    /// no `Host` block of the user applies.
    pub config: Option<&'a Path>,
    /// The vetted address of the host, so ssh connects there and not to
    /// whatever the name leads to a moment later.
    pub pin: Option<SshPin<'a>>,
}

/// `-o HostName=<ip> -o HostKeyAlias=<alias>`: connect to `ip`, look the host
/// key up under the name the user knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SshPin<'a> {
    pub ip: &'a str,
    pub alias: &'a str,
}

impl<'a> From<&'a Path> for Ssh<'a> {
    fn from(path: &'a Path) -> Self {
        Self {
            path,
            known_hosts_command: true,
            config: None,
            pin: None,
        }
    }
}

/// Whether the text of `ssh -V` names OpenSSH 8.5 or later. A text that does
/// not say counts as older: the one option is left out, never another.
pub fn supports_known_hosts_command(version: &str) -> bool {
    let numbers = version.strip_prefix("OpenSSH_").map(|rest| {
        let mut parts = rest
            .split(|c: char| !c.is_ascii_digit())
            .map(|n| n.parse::<u32>());
        (parts.next(), parts.next())
    });
    matches!(numbers, Some((Some(Ok(major)), Some(Ok(minor)))) if (major, minor) >= (8, 5))
}

/// `GIT_SSH_COMMAND` for the ssh program at `ssh`: an absolute, UTF-8 path
/// with no control character (the value is read by a shell). `Err` names it.
fn ssh_command(ssh: Ssh) -> Result<OsString, String> {
    let program = ssh
        .path
        .to_str()
        .filter(|p| ssh.path.is_absolute() && !p.chars().any(char::is_control))
        .ok_or_else(|| SSH_COMMAND.to_owned())?;
    let extra = if ssh.known_hosts_command {
        KNOWN_HOSTS_COMMAND
    } else {
        ""
    };
    let config = config_arg(ssh)?;
    let pin = pin_options(ssh)?;
    let quote = |text: &str| text.replace('\'', "'\\''");
    let config = if config == "/dev/null" {
        config
    } else {
        format!("'{}'", quote(&config))
    };
    Ok(format!(
        "'{}' -F {config} {SSH_OPTIONS}{extra}{NO_PROXY}{pin}",
        quote(program)
    )
    .into())
}

/// The pin options, or nothing. The address and the alias are plain text a
/// shell reads as one word each.
fn pin_options(ssh: Ssh) -> Result<String, String> {
    let Some(pin) = ssh.pin else {
        return Ok(String::new());
    };
    if !pin_valid(pin) {
        return Err(SSH_COMMAND.to_owned());
    }
    // `[host]:port` holds glob characters, so a shell gets it quoted.
    let alias = if pin.alias.contains('[') {
        format!("'{}'", pin.alias)
    } else {
        pin.alias.to_owned()
    };
    Ok(format!(" -o HostName={} -o HostKeyAlias={alias}", pin.ip))
}

/// An address and an alias (a name, or `[name]:port`) that are plain text.
fn pin_valid(pin: SshPin) -> bool {
    let plain = |text: &str, extra: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    plain(pin.ip, ".:") && plain(pin.alias, ".-[]:")
}

/// The path after `-F`: absolute, UTF-8, no control character.
fn config_arg(ssh: Ssh) -> Result<String, String> {
    match ssh.config {
        None => Ok("/dev/null".to_owned()),
        Some(path) => path
            .to_str()
            .filter(|p| path.is_absolute() && !p.chars().any(char::is_control))
            .map(str::to_owned)
            .ok_or_else(|| SSH_COMMAND.to_owned()),
    }
}

/// The arguments of `ssh -G`: the same config and `-o` options as the real
/// connection, without the proxy overrides (a proxy in the config must show).
pub fn ssh_g_args(ssh: Ssh) -> Vec<String> {
    let mut args = vec![
        "-F".to_owned(),
        config_arg(ssh).unwrap_or_else(|_| "/dev/null".to_owned()),
    ];
    let known = if ssh.known_hosts_command {
        KNOWN_HOSTS_COMMAND
    } else {
        ""
    };
    for word in format!("{SSH_OPTIONS}{known}").split(" -o ") {
        args.push("-o".to_owned());
        args.push(word.trim_start_matches("-o ").to_owned());
    }
    if let Some(pin) = ssh.pin.filter(|pin| pin_valid(*pin)) {
        let words = [
            format!("HostName={}", pin.ip),
            format!("HostKeyAlias={}", pin.alias),
        ];
        args.extend(words.into_iter().flat_map(|w| ["-o".to_owned(), w]));
    }
    args
}

/// The environment of the network step, in a fixed order. `PATH` keeps the
/// absolute entries outside every `writable` place, judged by where they
/// really lead. `ssh` is the absolute path of the ssh program.
pub fn net_env<'a>(
    read: &dyn Fn(&str) -> Option<OsString>,
    ssh: impl Into<Ssh<'a>>,
    writable: &[PathBuf],
) -> Result<Vec<(OsString, OsString)>, String> {
    let mut env = Vec::new();
    if let Some(path) = read("PATH").and_then(|raw| safe_path(&raw, writable)) {
        env.push((OsString::from("PATH"), path));
    }
    for name in NET_PASSED {
        let value = read(name).filter(|v| !ABSOLUTE.contains(&name) || Path::new(v).is_absolute());
        env.extend(value.map(|v| (OsString::from(name), v)));
    }
    env.extend(NET_FIXED.map(|(k, v)| (OsString::from(k), OsString::from(v))));
    env.push((OsString::from(SSH_COMMAND), ssh_command(ssh.into())?));
    Ok(env)
}

/// Builds the environment, checks it and puts it on `cmd` alone: the
/// inherited one is cleared first. Nothing is touched when it is refused.
pub fn apply<'a>(
    cmd: &mut Command,
    read: &dyn Fn(&str) -> Option<OsString>,
    ssh: impl Into<Ssh<'a>>,
    writable: &[PathBuf],
) -> Result<(), String> {
    let ssh = ssh.into();
    let env = net_env(read, ssh, writable)?;
    check_net_env(&env, ssh)?;
    cmd.env_clear().envs(env);
    Ok(())
}

/// `raw` without its relative entries and the ones in a writable place; `None`
/// when none is left.
fn safe_path(raw: &OsString, writable: &[PathBuf]) -> Option<OsString> {
    let real = |p: &Path| nearest_real(p).unwrap_or_else(|_| p.to_path_buf());
    let places: Vec<PathBuf> = writable.iter().flat_map(|w| [w.clone(), real(w)]).collect();
    // An entry that cannot be resolved (a dangling link, a loop, a `..`) is
    // dropped: it could be made to lead into a writable place later.
    let kept: Vec<PathBuf> = std::env::split_paths(raw)
        .filter(|entry| {
            entry.is_absolute()
                && nearest_real(entry).is_ok_and(|resolved| {
                    !places
                        .iter()
                        .any(|w| entry.starts_with(w) || resolved.starts_with(w))
                })
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    std::env::join_paths(kept).ok()
}

/// Asserts the result of [`net_env`], as `check_env` does for the jail: only
/// allowed names, each once, every fixed name with its exact value, path
/// values absolute, `GIT_SSH_COMMAND` equal to the one recomputed for `ssh`.
/// `Err` names the first offender.
pub fn check_net_env<'a>(
    env: &[(OsString, OsString)],
    ssh: impl Into<Ssh<'a>>,
) -> Result<(), String> {
    let want_ssh = ssh_command(ssh.into())?;
    let mut seen = Vec::new();
    for (name, value) in env {
        let key = name.to_string_lossy().into_owned();
        let known = key == "PATH" || key == SSH_COMMAND || NET_PASSED.contains(&key.as_str());
        let fixed = NET_FIXED.iter().find(|(k, _)| *k == key);
        let wrong = match fixed {
            Some((_, want)) => value != *want,
            None if key == SSH_COMMAND => *value != want_ssh,
            None if ABSOLUTE.contains(&key.as_str()) => !Path::new(value).is_absolute(),
            None => !known,
        };
        if wrong || seen.contains(&key) {
            return Err(key);
        }
        seen.push(key);
    }
    let missing = NET_FIXED.iter().map(|(k, _)| *k).chain([SSH_COMMAND]);
    match missing.into_iter().find(|k| !seen.iter().any(|s| s == k)) {
        Some(name) => Err(name.to_owned()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Env = Vec<(OsString, OsString)>;

    fn ssh() -> &'static Path {
        Path::new("/usr/bin/ssh")
    }

    fn build(vars: &[(&str, &str)], writable: &[PathBuf]) -> Env {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        net_env(
            &|name| map.get(name).cloned(),
            Path::new("/usr/bin/ssh"),
            writable,
        )
        .unwrap()
    }

    fn get<'a>(env: &'a Env, name: &str) -> Option<&'a OsString> {
        env.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    // Spec (git-remote, hardened environment): the allowlist scenario.
    #[test]
    fn drops_inherited_git_vars_ld_preload_pager() {
        let env = build(
            &[
                ("GIT_DIR", "/evil"),
                ("GIT_SSH_COMMAND", "evil"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_EXEC_PATH", "/evil"),
                ("LD_PRELOAD", "/evil.so"),
                ("PAGER", "evil"),
                ("DISPLAY", ":0"),
                ("SSH_ASKPASS", "/evil"),
                ("SSH_SK_PROVIDER", "/evil.so"),
                ("SSH_AUTH_SOCK", "/run/agent"),
            ],
            &[],
        );
        for name in [
            "SSH_SK_PROVIDER",
            "GIT_DIR",
            "GIT_CONFIG_COUNT",
            "GIT_EXEC_PATH",
            "LD_PRELOAD",
            "PAGER",
            "DISPLAY",
            "SSH_ASKPASS",
        ] {
            assert_eq!(get(&env, name), None, "{name}");
        }
        let ssh = get(&env, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert_ne!(ssh, "evil");
        assert!(
            ssh.starts_with("'/usr/bin/ssh' -F /dev/null -o BatchMode=yes "),
            "{ssh}"
        );
        assert_eq!(get(&env, "GIT_TERMINAL_PROMPT").unwrap(), "0");
        assert_eq!(get(&env, "LC_ALL").unwrap(), "C");
    }

    #[test]
    fn drops_gh_token_github_token() {
        let env = build(
            &[
                ("GH_TOKEN", "AAAAAAAA"),
                ("GITHUB_TOKEN", "BBBBBBBB"),
                ("HOME", "/home/u"),
            ],
            &[],
        );
        assert_eq!(get(&env, "HOME").unwrap(), "/home/u");
        for (k, v) in &env {
            let text = format!("{k:?}={v:?}");
            assert!(
                !text.contains("TOKEN") && !text.contains("AAAAAAAA") && !text.contains("BBBBBBBB"),
                "{text}"
            );
        }
    }

    #[test]
    fn passes_ssh_auth_sock_dbus_xdg_proxy() {
        let vars = [
            ("HOME", "/home/u"),
            ("USER", "u"),
            ("SSH_AUTH_SOCK", "/run/agent"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/bus"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("XDG_CONFIG_HOME", "/home/u/.config"),
            ("HTTPS_PROXY", "http://proxy:3128"),
            ("no_proxy", "localhost"),
            ("SSL_CERT_FILE", "/etc/ca.pem"),
        ];
        let env = build(&vars, &[]);
        for (name, value) in vars {
            assert_eq!(get(&env, name).unwrap(), value, "{name}");
        }
        let relative = build(&[("XDG_CONFIG_HOME", "rel/config")], &[]);
        assert_eq!(get(&relative, "XDG_CONFIG_HOME"), None);
    }

    #[test]
    fn ssh_command_fixed_batchmode() {
        let env = build(&[], &[]);
        let want = "'/usr/bin/ssh' -F /dev/null -o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no \
                    -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes \
                    -o PermitLocalCommand=no -o ConnectTimeout=15 -o ControlMaster=no -o ControlPath=none \
                    -o VerifyHostKeyDNS=no -o KnownHostsCommand=none \
                    -o ProxyCommand=none -o ProxyJump=none";
        assert_eq!(get(&env, "GIT_SSH_COMMAND").unwrap(), want);
        let quoted = net_env(&|_| None, Path::new("/opt/o'dd dir/ssh"), &[]).unwrap();
        let cmd = get(&quoted, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(
            cmd.starts_with("'/opt/o'\\''dd dir/ssh' -F /dev/null -o BatchMode=yes"),
            "{cmd}"
        );
        assert_eq!(get(&env, "SSH_ASKPASS_REQUIRE").unwrap(), "never");
        assert_eq!(get(&env, "GCM_INTERACTIVE").unwrap(), "never");
    }

    // Review C1: ssh reads one vetted config file, and no proxy can come from it.
    #[test]
    fn ssh_command_names_the_vetted_config_and_forces_no_proxy() {
        let cfg = Path::new("/home/u/.ssh/config");
        let ssh = Ssh {
            path: ssh(),
            known_hosts_command: true,
            config: Some(cfg),
            pin: None,
        };
        let cmd = net_env(&|_| None, ssh, &[]).unwrap();
        let cmd = get(&cmd, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(
            cmd.starts_with("'/usr/bin/ssh' -F '/home/u/.ssh/config' -o BatchMode=yes"),
            "{cmd}"
        );
        assert!(
            cmd.ends_with("-o ProxyCommand=none -o ProxyJump=none"),
            "{cmd}"
        );
        let odd = Ssh {
            config: Some(Path::new("/h/it's/config")),
            pin: None,
            ..ssh
        };
        assert!(
            net_env(&|_| None, odd, &[])
                .unwrap()
                .iter()
                .any(|(_, v)| v.to_str().unwrap().contains("-F '/h/it'\\''s/config'"))
        );
        let relative = Ssh {
            config: Some(Path::new("config")),
            pin: None,
            ..ssh
        };
        assert!(net_env(&|_| None, relative, &[]).is_err());
    }

    // `ssh -G` gets the options of the real connection, without the proxy
    // overrides, so a proxy in the config shows in its output and is refused.
    #[test]
    fn ssh_g_args_are_the_connection_options_without_proxy_overrides() {
        let ssh = Ssh {
            path: ssh(),
            known_hosts_command: true,
            config: Some(Path::new("/c")),
            pin: None,
        };
        let args = ssh_g_args(ssh);
        assert_eq!(&args[..3], ["-F", "/c", "-o"]);
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_owned()));
        assert!(args.contains(&"KnownHostsCommand=none".to_owned()));
        assert!(!args.iter().any(|a| a.starts_with("Proxy")));
        let old = ssh_g_args(Ssh {
            known_hosts_command: false,
            ..ssh
        });
        assert!(!old.contains(&"KnownHostsCommand=none".to_owned()));
        assert_eq!(
            ssh_g_args(Ssh::from(Path::new("/usr/bin/ssh")))[..2],
            ["-F", "/dev/null"]
        );
    }

    #[test]
    fn askpass_empty() {
        let env = build(&[("GIT_ASKPASS", "/evil"), ("SSH_ASKPASS", "/evil")], &[]);
        assert_eq!(get(&env, "GIT_ASKPASS").unwrap(), "");
    }

    #[test]
    fn path_scrubbed_writable_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (work, bin, other) = (
            dir.path().join("work"),
            dir.path().join("work/bin"),
            dir.path().join("other"),
        );
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&bin, &link).unwrap();
        let path = std::env::join_paths([
            Path::new("/usr/bin"),
            bin.as_path(),
            link.as_path(),
            Path::new("rel/bin"),
            other.as_path(),
        ])
        .unwrap();
        let env = net_env(
            &|n| (n == "PATH").then(|| path.clone()),
            Path::new("/usr/bin/ssh"),
            &[work],
        )
        .unwrap();
        let kept: Vec<PathBuf> = std::env::split_paths(get(&env, "PATH").unwrap()).collect();
        assert_eq!(kept, vec![PathBuf::from("/usr/bin"), other]);
        let none = net_env(
            &|n| (n == "PATH").then(|| OsString::from("rel")),
            Path::new("/usr/bin/ssh"),
            &[],
        )
        .unwrap();
        assert_eq!(get(&none, "PATH"), None);
    }

    #[test]
    fn check_net_env_rejects_extra() {
        let good = build(&[("HOME", "/home/u"), ("PATH", "/usr/bin")], &[]);
        assert_eq!(check_net_env(&good, ssh()), Ok(()));
        let with = |name: &str, value: &str| {
            let mut env = good.clone();
            env.push((name.into(), value.into()));
            env
        };
        for name in ["GIT_DIR", "GH_TOKEN", "LD_PRELOAD", "GIT_CONFIG_GLOBAL"] {
            assert_eq!(check_net_env(&with(name, "x"), ssh()), Err(name.to_owned()));
        }
        let mut loud = good.clone();
        loud.retain(|(k, _)| k != "GIT_ASKPASS");
        loud.push(("GIT_ASKPASS".into(), "/evil".into()));
        assert_eq!(check_net_env(&loud, ssh()), Err("GIT_ASKPASS".to_owned()));
        let mut quiet = good.clone();
        quiet.retain(|(k, _)| k != "GIT_SSH_COMMAND");
        assert_eq!(
            check_net_env(&quiet, ssh()),
            Err("GIT_SSH_COMMAND".to_owned())
        );
    }

    // Review: every fixed name must be present with its exact value.
    #[test]
    fn check_net_env_requires_every_fixed_name() {
        let good = build(&[("HOME", "/home/u")], &[]);
        for (name, _) in NET_FIXED {
            let mut env = good.clone();
            env.retain(|(k, _)| k != name);
            assert_eq!(check_net_env(&env, ssh()), Err(name.to_owned()), "{name}");
        }
        let mut wrong = good.clone();
        wrong
            .iter_mut()
            .filter(|(k, _)| k == "LC_ALL")
            .for_each(|(_, v)| *v = "en_US".into());
        assert_eq!(check_net_env(&wrong, ssh()), Err("LC_ALL".to_owned()));
    }

    // Review: GIT_SSH_COMMAND must be the recomputed string, not just batch mode.
    #[test]
    fn check_net_env_ssh_command_must_equal_recomputed() {
        let good = build(&[], &[]);
        let swap = |value: &str| {
            let mut env = good.clone();
            env.iter_mut()
                .filter(|(k, _)| k == "GIT_SSH_COMMAND")
                .for_each(|(_, v)| *v = value.into());
            env
        };
        let weak = "'/usr/bin/ssh' -o BatchMode=yes -o ProxyCommand=evil";
        assert_eq!(
            check_net_env(&swap(weak), ssh()),
            Err("GIT_SSH_COMMAND".to_owned())
        );
        let other = good
            .iter()
            .find(|(k, _)| k == "GIT_SSH_COMMAND")
            .unwrap()
            .1
            .clone();
        assert_eq!(check_net_env(&swap(other.to_str().unwrap()), ssh()), Ok(()));
        assert_eq!(
            check_net_env(&swap(other.to_str().unwrap()), Path::new("/opt/ssh")),
            Err("GIT_SSH_COMMAND".to_owned())
        );
    }

    #[test]
    fn path_valued_vars_must_be_absolute() {
        let names = [
            "HOME",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "SSH_AUTH_SOCK",
            "XDG_CONFIG_HOME",
            "XDG_RUNTIME_DIR",
        ];
        for name in names {
            let relative = build(&[(name, "rel/x")], &[]);
            assert_eq!(get(&relative, name), None, "{name} passed");
            let mut env = build(&[], &[]);
            env.push((name.into(), "rel/x".into()));
            assert_eq!(check_net_env(&env, ssh()), Err(name.to_owned()), "{name}");
            let absolute = build(&[(name, "/abs/x")], &[]);
            assert_eq!(get(&absolute, name).unwrap(), "/abs/x");
        }
    }

    #[test]
    fn duplicate_keys_refused() {
        let mut env = build(&[("HOME", "/home/u")], &[]);
        env.push(("HOME".into(), "/home/other".into()));
        assert_eq!(check_net_env(&env, ssh()), Err("HOME".to_owned()));
    }

    #[test]
    fn a_path_entry_that_cannot_be_resolved_or_leads_into_a_writable_place_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        // A link to a folder a worker can create later.
        std::os::unix::fs::symlink(work.join("later"), home.join("dangling")).unwrap();
        std::os::unix::fs::symlink(home.join("loop"), home.join("loop")).unwrap();
        let writable = [work.clone()];
        let path = |entries: &[PathBuf]| std::env::join_paths(entries).unwrap();
        let kept = |entries: &[PathBuf]| safe_path(&path(entries), &writable);
        assert_eq!(kept(&[home.join("bin")]), Some(path(&[home.join("bin")])));
        for bad in [
            home.join("dangling"),
            home.join("loop"),
            home.join("bin/../bin"),
        ] {
            assert_eq!(kept(std::slice::from_ref(&bad)), None, "{bad:?}");
            let both = kept(&[bad.clone(), home.join("bin")]);
            assert_eq!(both, Some(path(&[home.join("bin")])), "{bad:?}");
        }
        assert_eq!(kept(&[work.join("later")]), None);
    }

    #[test]
    fn net_env_refuses_an_unusable_ssh_path() {
        use std::os::unix::ffi::OsStrExt;
        let bad: [&Path; 4] = [
            Path::new("ssh"),
            Path::new("/usr/bin/ssh\n-o ProxyCommand=x"),
            Path::new("/usr/bin/ss\0h"),
            Path::new(std::ffi::OsStr::from_bytes(b"/usr/bin/ss\xffh")),
        ];
        for ssh in bad {
            assert_eq!(
                net_env(&|_| None, ssh, &[]),
                Err("GIT_SSH_COMMAND".to_owned()),
                "{ssh:?}"
            );
        }
    }

    // Review: `apply` clears the command's environment, sets ours and checks it.
    #[test]
    fn apply_clears_inherited_env_and_sets_ours() {
        let mut cmd = std::process::Command::new("git");
        cmd.env("GIT_DIR", "/evil").env("LD_PRELOAD", "/evil.so");
        let read = |n: &str| (n == "HOME").then(|| OsString::from("/home/u"));
        assert_eq!(apply(&mut cmd, &read, ssh(), &[]), Ok(()));
        let set: Vec<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_some())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert!(
            set.contains(&"HOME".to_owned()) && set.contains(&"GIT_SSH_COMMAND".to_owned()),
            "{set:?}"
        );
        assert!(
            !set.contains(&"GIT_DIR".to_owned()) && !set.contains(&"LD_PRELOAD".to_owned()),
            "{set:?}"
        );
        let mut bad = std::process::Command::new("git");
        let result = apply(&mut bad, &read, Path::new("ssh"), &[]);
        assert_eq!(result, Err("GIT_SSH_COMMAND".to_owned()));
        assert_eq!(bad.get_envs().count(), 0);
    }

    // S1b decision: IdentitiesOnly would break agent-only keys, so it is out.
    #[test]
    fn identities_only_is_not_forced() {
        let env = build(&[], &[]);
        let cmd = get(&env, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(!cmd.contains("IdentitiesOnly"), "{cmd}");
        assert!(cmd.contains("-o ControlMaster=no") && cmd.contains("-o KnownHostsCommand=none"));
    }

    // S1b decision: on ssh older than 8.5 only KnownHostsCommand is left out.
    #[test]
    fn old_ssh_leaves_out_only_known_hosts_command() {
        let old = Ssh {
            path: ssh(),
            known_hosts_command: false,
            config: None,
            pin: None,
        };
        let modern = Ssh {
            path: ssh(),
            known_hosts_command: true,
            config: None,
            pin: None,
        };
        let env = net_env(&|_| None, old, &[]).unwrap();
        let cmd = get(&env, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(!cmd.contains("KnownHostsCommand"), "{cmd}");
        let full = get(&build(&[], &[]), "GIT_SSH_COMMAND")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(cmd, full.replace(" -o KnownHostsCommand=none", ""));
        assert_eq!(check_net_env(&env, old), Ok(()));
        assert_eq!(
            check_net_env(&env, modern),
            Err("GIT_SSH_COMMAND".to_owned())
        );
    }

    // Review (judgment day): the connection goes to the vetted address, and the
    // host key is looked up under the name the user knows.
    #[test]
    fn ssh_pin_adds_hostname_and_hostkeyalias_and_refuses_odd_values() {
        let pin = |ip, alias| Ssh {
            path: ssh(),
            known_hosts_command: true,
            config: None,
            pin: Some(SshPin { ip, alias }),
        };
        let env = net_env(&|_| None, pin("203.0.113.7", "git.example.com"), &[]).unwrap();
        let command = get(&env, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(
            command.ends_with(" -o HostName=203.0.113.7 -o HostKeyAlias=git.example.com"),
            "{command}"
        );
        assert!(check_net_env(&env, pin("203.0.113.7", "git.example.com")).is_ok());
        assert!(check_net_env(&env, pin("203.0.113.8", "git.example.com")).is_err());
        for (ip, alias) in [
            ("1.2.3.4; id", "h.example"),
            ("1.2.3.4", "a b"),
            ("", "h"),
            ("::1", "$h"),
        ] {
            assert!(
                net_env(&|_| None, pin(ip, alias), &[]).is_err(),
                "{ip} {alias}"
            );
        }
        let plain = net_env(&|_| None, ssh(), &[]).unwrap();
        let plain = get(&plain, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(!plain.contains("HostName"), "{plain}");
    }

    // Review round 2: `[host]:port` is a valid alias, quoted for the shell and
    // plain in the argv of `ssh -G`.
    #[test]
    fn a_host_and_port_alias_is_quoted_and_reaches_ssh_g() {
        let pin = SshPin {
            ip: "203.0.113.7",
            alias: "[git.example.com]:2222",
        };
        let ssh = Ssh {
            path: ssh(),
            known_hosts_command: true,
            config: None,
            pin: Some(pin),
        };
        let env = net_env(&|_| None, ssh, &[]).unwrap();
        let command = get(&env, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(
            command.ends_with(" -o HostKeyAlias='[git.example.com]:2222'"),
            "{command}"
        );
        assert!(check_net_env(&env, ssh).is_ok());
        let args = ssh_g_args(ssh);
        assert!(args.windows(2).any(|w| w == ["-o", "HostName=203.0.113.7"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["-o", "HostKeyAlias=[git.example.com]:2222"])
        );
        for alias in ["[a b]:22", "[h];id:22", "$(x)"] {
            let odd = Ssh {
                pin: Some(SshPin {
                    ip: "1.2.3.4",
                    alias,
                }),
                ..ssh
            };
            assert!(net_env(&|_| None, odd, &[]).is_err(), "{alias}");
        }
    }

    #[test]
    fn ssh_version_text_decides_known_hosts_command() {
        for (text, want) in [
            (
                "OpenSSH_10.0p2 Debian-7+deb13u4, OpenSSL 3.5.6 7 Apr 2026",
                true,
            ),
            ("OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL 3.0.13", true),
            ("OpenSSH_8.5p1, OpenSSL 1.1.1k", true),
            ("OpenSSH_8.4p1 Debian-5, OpenSSL 1.1.1n", false),
            ("OpenSSH_7.9p1", false),
            ("OpenSSH_8.10p1", true),
            ("something else", false),
            ("", false),
        ] {
            assert_eq!(supports_known_hosts_command(text), want, "{text}");
        }
    }
}

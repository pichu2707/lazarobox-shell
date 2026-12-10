//! The environment of the network step: rebuilt from an allowlist, never
//! inherited. It is the only unjailed git, so nothing else gets through.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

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
/// connection, no DNS host keys, no known-hosts program, only the configured
/// identities, a timeout.
const SSH_OPTIONS: &str = "-o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no \
    -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes \
    -o PermitLocalCommand=no -o ConnectTimeout=15 -o ControlMaster=no -o ControlPath=none \
    -o VerifyHostKeyDNS=no -o KnownHostsCommand=none -o IdentitiesOnly=yes";
/// Values that name a file or a socket: they must be absolute.
const ABSOLUTE: [&str; 6] = [
    "HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
];

/// `GIT_SSH_COMMAND` for the ssh program at `ssh`: an absolute, UTF-8 path
/// with no control character (the value is read by a shell). `Err` names it.
fn ssh_command(ssh: &Path) -> Result<OsString, String> {
    let program = ssh
        .to_str()
        .filter(|p| ssh.is_absolute() && !p.chars().any(char::is_control))
        .ok_or_else(|| SSH_COMMAND.to_owned())?;
    Ok(format!("'{}' {SSH_OPTIONS}", program.replace('\'', "'\\''")).into())
}

/// The environment of the network step, in a fixed order. `PATH` keeps the
/// absolute entries outside every `writable` place, judged by where they
/// really lead. `ssh` is the absolute path of the ssh program.
pub fn net_env(
    read: &dyn Fn(&str) -> Option<OsString>,
    ssh: &Path,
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
    env.push((OsString::from(SSH_COMMAND), ssh_command(ssh)?));
    Ok(env)
}

/// Builds the environment, checks it and puts it on `cmd` alone: the
/// inherited one is cleared first. Nothing is touched when it is refused.
pub fn apply(
    cmd: &mut Command,
    read: &dyn Fn(&str) -> Option<OsString>,
    ssh: &Path,
    writable: &[PathBuf],
) -> Result<(), String> {
    let env = net_env(read, ssh, writable)?;
    check_net_env(&env, ssh)?;
    cmd.env_clear().envs(env);
    Ok(())
}

/// `raw` without its relative entries and the ones in a writable place; `None`
/// when none is left.
fn safe_path(raw: &OsString, writable: &[PathBuf]) -> Option<OsString> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let places: Vec<PathBuf> = writable.iter().flat_map(|w| [w.clone(), real(w)]).collect();
    let kept: Vec<PathBuf> = std::env::split_paths(raw)
        .filter(|entry| {
            let resolved = real(entry);
            entry.is_absolute()
                && !places
                    .iter()
                    .any(|w| entry.starts_with(w) || resolved.starts_with(w))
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
pub fn check_net_env(env: &[(OsString, OsString)], ssh: &Path) -> Result<(), String> {
    let want_ssh = ssh_command(ssh)?;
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
                ("SSH_AUTH_SOCK", "/run/agent"),
            ],
            &[],
        );
        for name in [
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
        assert!(ssh.starts_with("'/usr/bin/ssh' -o BatchMode=yes "), "{ssh}");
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
        let want = "'/usr/bin/ssh' -o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no \
                    -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes \
                    -o PermitLocalCommand=no -o ConnectTimeout=15 -o ControlMaster=no -o ControlPath=none \
                    -o VerifyHostKeyDNS=no -o KnownHostsCommand=none -o IdentitiesOnly=yes";
        assert_eq!(get(&env, "GIT_SSH_COMMAND").unwrap(), want);
        let quoted = net_env(&|_| None, Path::new("/opt/o'dd dir/ssh"), &[]).unwrap();
        let cmd = get(&quoted, "GIT_SSH_COMMAND").unwrap().to_str().unwrap();
        assert!(
            cmd.starts_with("'/opt/o'\\''dd dir/ssh' -o BatchMode=yes"),
            "{cmd}"
        );
        assert_eq!(get(&env, "SSH_ASKPASS_REQUIRE").unwrap(), "never");
        assert_eq!(get(&env, "GCM_INTERACTIVE").unwrap(), "never");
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
}

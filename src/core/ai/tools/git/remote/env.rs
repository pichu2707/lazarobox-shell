//! The environment of the network step: rebuilt from an allowlist, never
//! inherited. It is the only unjailed git, so nothing else gets through.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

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
/// forwarding (the agent never reaches a host a config rewrote), a timeout.
const SSH_OPTIONS: &str = "-o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no \
    -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes \
    -o PermitLocalCommand=no -o ConnectTimeout=15";

/// The environment of the network step, in a fixed order. `PATH` keeps the
/// absolute entries outside every `writable` place, judged by where they
/// really lead. `ssh` is the absolute path of the ssh program.
pub fn net_env(
    read: &dyn Fn(&str) -> Option<OsString>,
    ssh: &Path,
    writable: &[PathBuf],
) -> Vec<(OsString, OsString)> {
    let mut env = Vec::new();
    if let Some(path) = read("PATH").and_then(|raw| safe_path(&raw, writable)) {
        env.push((OsString::from("PATH"), path));
    }
    for name in NET_PASSED {
        let value = read(name).filter(|v| name != "XDG_CONFIG_HOME" || Path::new(v).is_absolute());
        env.extend(value.map(|v| (OsString::from(name), v)));
    }
    env.extend(NET_FIXED.map(|(k, v)| (OsString::from(k), OsString::from(v))));
    let program = ssh.to_string_lossy().replace('\'', "'\\''");
    env.push((
        OsString::from(SSH_COMMAND),
        format!("'{program}' {SSH_OPTIONS}").into(),
    ));
    env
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
/// allowed names, the fixed values intact, ssh in batch mode. `Err` names the
/// first offender.
pub fn check_net_env(env: &[(OsString, OsString)]) -> Result<(), String> {
    for (name, value) in env {
        let key = name.to_string_lossy().into_owned();
        let fixed = NET_FIXED.iter().find(|(k, _)| *k == key);
        let known = key == "PATH" || key == SSH_COMMAND || NET_PASSED.contains(&key.as_str());
        let wrong = match fixed {
            Some((_, want)) => value != *want,
            None if key == SSH_COMMAND => !value.to_string_lossy().contains("BatchMode=yes"),
            None => !known,
        };
        if wrong {
            return Err(key);
        }
    }
    if env.iter().any(|(k, _)| k == SSH_COMMAND) {
        Ok(())
    } else {
        Err(SSH_COMMAND.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Env = Vec<(OsString, OsString)>;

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
                    -o PermitLocalCommand=no -o ConnectTimeout=15";
        assert_eq!(get(&env, "GIT_SSH_COMMAND").unwrap(), want);
        let quoted = net_env(&|_| None, Path::new("/opt/o'dd dir/ssh"), &[]);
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
        );
        let kept: Vec<PathBuf> = std::env::split_paths(get(&env, "PATH").unwrap()).collect();
        assert_eq!(kept, vec![PathBuf::from("/usr/bin"), other]);
        let none = net_env(
            &|n| (n == "PATH").then(|| OsString::from("rel")),
            Path::new("/usr/bin/ssh"),
            &[],
        );
        assert_eq!(get(&none, "PATH"), None);
    }

    #[test]
    fn check_net_env_rejects_extra() {
        let good = build(&[("HOME", "/home/u"), ("PATH", "/usr/bin")], &[]);
        assert_eq!(check_net_env(&good), Ok(()));
        let with = |name: &str, value: &str| {
            let mut env = good.clone();
            env.push((name.into(), value.into()));
            env
        };
        for name in ["GIT_DIR", "GH_TOKEN", "LD_PRELOAD", "GIT_CONFIG_GLOBAL"] {
            assert_eq!(check_net_env(&with(name, "x")), Err(name.to_owned()));
        }
        let mut loud = good.clone();
        loud.retain(|(k, _)| k != "GIT_ASKPASS");
        loud.push(("GIT_ASKPASS".into(), "/evil".into()));
        assert_eq!(check_net_env(&loud), Err("GIT_ASKPASS".to_owned()));
        let mut quiet = good.clone();
        quiet.retain(|(k, _)| k != "GIT_SSH_COMMAND");
        assert_eq!(check_net_env(&quiet), Err("GIT_SSH_COMMAND".to_owned()));
    }
}

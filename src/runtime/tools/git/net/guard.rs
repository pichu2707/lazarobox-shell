//! What the network step trusts, checked: the files ssh and git read, the
//! output of `ssh -G`, the scratch parent and the git version. Everything here
//! fails closed: a path that cannot be judged is refused.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use super::NetFault;

/// Most config files followed through `Include` (ssh allows 16 levels).
const MAX_FILES: usize = 64;
const MAX_DEPTH: usize = 6;
/// The oldest git the design was checked on.
const GIT_MIN: (u32, u32) = (2, 32);

/// Where `path` really is: its longest existing ancestor, canonical, with the
/// part that does not exist yet put back. A path that is relative, has `..`,
/// or ends in a dangling link is an error.
pub fn nearest_real(path: &Path) -> io::Result<PathBuf> {
    let bad = |_| io::Error::from(io::ErrorKind::InvalidInput);
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(bad(()));
    }
    let (mut at, mut tail) = (path.to_path_buf(), Vec::new());
    loop {
        match std::fs::canonicalize(&at) {
            Ok(mut real) => {
                real.extend(tail.iter().rev());
                return Ok(real);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(&at).is_ok() {
                    return Err(e);
                }
                let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
                    return Err(e);
                };
                tail.push(name.to_owned());
                at = parent.to_path_buf();
            }
            Err(e) => return Err(e),
        }
    }
}

/// Refuses every file that is, or would be, in a place a worker can write.
pub fn vet_files(files: &[PathBuf], writable: &[PathBuf]) -> Result<(), NetFault> {
    let places: Vec<PathBuf> = writable
        .iter()
        .map(|w| std::fs::canonicalize(w).unwrap_or_else(|_| w.clone()))
        .collect();
    for file in files {
        match nearest_real(file) {
            Ok(real) if !places.iter().any(|w| real.starts_with(w)) => {}
            _ => return Err(NetFault::Config(file.clone())),
        }
    }
    Ok(())
}

/// Where `getpwuid_r` starts and stops growing its buffer.
pub(super) const PW_START: usize = 1024;
pub(super) const PW_MAX: usize = 64 * 1024;

/// The home directory of the user, as the password database says (ssh reads
/// `~/.ssh/config` there, whatever `$HOME` holds).
pub fn passwd_home() -> Option<PathBuf> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    home_of(unsafe { libc::geteuid() }, PW_START, PW_MAX)
}

/// The home of `uid`: `getpwuid_r` with a buffer that starts at `start` bytes
/// and doubles on `ERANGE` up to `max`. `None` when it is not found.
pub(super) fn home_of(uid: libc::uid_t, start: usize, max: usize) -> Option<PathBuf> {
    let mut buf = vec![0u8; start];
    loop {
        // SAFETY: an all-zero `passwd` is a valid out-parameter.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `entry`, `buf` and `found` outlive the call, and the length
        // given is the buffer's own.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < max {
            buf.resize((buf.len() * 2).clamp(1, max), 0);
            continue;
        }
        if rc != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: on success `pw_dir` is a NUL-terminated string in `buf`.
        let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
        return Some(PathBuf::from(OsStr::from_bytes(dir.to_bytes())));
    }
}

/// Whether `name` matches `pattern`, which may hold `*` and `?`.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            glob(&pattern[1..], name) || (!name.is_empty() && glob(pattern, &name[1..]))
        }
        (Some(b'?'), Some(_)) => glob(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => glob(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// The files an `Include` line names: a literal path is kept even when it
/// does not exist (it could be planted), a pattern gives what it matches now.
fn includes(text: &str, base: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for line in text.lines().map(str::trim) {
        let rest = line.get(..7).filter(|k| k.eq_ignore_ascii_case("include"));
        let args = rest
            .and_then(|_| line.get(7..))
            .filter(|a| a.starts_with(char::is_whitespace) || a.starts_with('='));
        for word in args
            .iter()
            .flat_map(|a| a.trim_start_matches(['=', ' ', '\t']).split_whitespace())
        {
            let word = word.trim_matches('"');
            let path = match word.strip_prefix("~/") {
                Some(rest) => base.parent().unwrap_or(base).join(rest),
                None => base.join(word),
            };
            let name = path
                .file_name()
                .map(|n| n.as_bytes().to_vec())
                .unwrap_or_default();
            if name.contains(&b'*') || name.contains(&b'?') {
                let dir = path.parent().unwrap_or(base);
                let mut hits: Vec<PathBuf> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| glob(&name, e.file_name().as_bytes()))
                    .map(|e| e.path())
                    .collect();
                hits.sort();
                found.extend(hits);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// Every file ssh would read for this user and system: the user config
/// (when there is one), the system config, and each `Include`, followed to a
/// bounded depth. Missing files stay in the list.
pub fn ssh_config_files(user: Option<&Path>, system: &Path) -> Vec<PathBuf> {
    let mut queue: Vec<(PathBuf, PathBuf, usize)> =
        vec![(system.join("ssh_config"), system.to_path_buf(), 0)];
    if let Some(user) = user {
        queue.push((
            user.to_path_buf(),
            user.parent().unwrap_or(Path::new("/")).to_path_buf(),
            0,
        ));
    }
    let (mut seen, mut files) = (HashSet::new(), Vec::new());
    while let Some((file, base, depth)) = queue.pop() {
        if files.len() >= MAX_FILES || !seen.insert(file.clone()) {
            continue;
        }
        if depth < MAX_DEPTH
            && let Ok(text) = std::fs::read_to_string(&file)
        {
            queue.extend(
                includes(&text, &base)
                    .into_iter()
                    .map(|f| (f, base.clone(), depth + 1)),
            );
        }
        files.push(file);
    }
    files
}

/// The global git config places: `~/.gitconfig`, the XDG one (or
/// `~/.config/git/config`) and the system one.
pub fn git_config_files(home: &Path, xdg: Option<&Path>, system: &Path) -> Vec<PathBuf> {
    let config = xdg.map_or_else(|| home.join(".config"), Path::to_path_buf);
    vec![
        home.join(".gitconfig"),
        config.join("git/config"),
        system.join("gitconfig"),
    ]
}

/// Refuses what `ssh -G` says ssh would run: a proxy, a local command, a
/// known-hosts program, a PKCS#11 or security-key provider library.
pub fn check_ssh_g(text: &str) -> Result<(), NetFault> {
    for line in text.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let value = value.trim();
        let bad = match key {
            "proxycommand" | "proxyjump" | "knownhostscommand" | "pkcs11provider" => {
                value != "none"
            }
            "localcommand" => true,
            "permitlocalcommand" => value == "yes",
            "securitykeyprovider" => !matches!(value, "internal" | "none"),
            _ => false,
        };
        if bad {
            return Err(NetFault::SshOption(key.to_owned()));
        }
    }
    Ok(())
}

/// The absolute files `ssh -G` names: known-hosts files and the agent socket.
pub fn files_named_by(text: &str) -> Vec<PathBuf> {
    const KEYS: [&str; 3] = [
        "userknownhostsfile",
        "globalknownhostsfile",
        "identityagent",
    ];
    text.lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(key, _)| KEYS.contains(key))
        .flat_map(|(_, value)| value.split_whitespace())
        .filter(|v| v.starts_with('/'))
        .map(PathBuf::from)
        .collect()
}

/// The scratch parent: a real directory (not a link) of this user, with no
/// access for group or others.
pub fn check_parent(parent: &Path) -> Result<(), NetFault> {
    let meta = std::fs::symlink_metadata(parent).map_err(|_| NetFault::Parent)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let ours = meta.uid() == unsafe { libc::geteuid() };
    if meta.file_type().is_dir() && ours && meta.mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(NetFault::Parent)
    }
}

/// The `(major, minor)` of `git --version`, when it is one the design was
/// checked on.
pub fn git_version(text: &str) -> Option<(u32, u32)> {
    let version = text.trim().strip_prefix("git version ")?;
    let mut parts = version
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse::<u32>());
    match (parts.next(), parts.next()) {
        (Some(Ok(a)), Some(Ok(b))) if (a, b) >= GIT_MIN => Some((a, b)),
        _ => None,
    }
}

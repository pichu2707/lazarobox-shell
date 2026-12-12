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

/// Splits the arguments of an `Include` line like ssh does: on blanks, with a
/// double-quoted word keeping its blanks. `None` for an unclosed quote.
fn split_words(args: &str) -> Option<Vec<String>> {
    let (mut words, mut word) = (Vec::new(), String::new());
    let (mut quoted, mut open) = (false, false);
    for c in args.chars() {
        match c {
            '"' => (quoted, open) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if std::mem::take(&mut open) {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => {
                word.push(c);
                open = true;
            }
        }
    }
    if open {
        words.push(word);
    }
    (!quoted).then_some(words)
}

/// The path an `Include` word means: `~/` is the passwd home, a relative path
/// is read against `~/.ssh`. A token (`%`, `$`), `~user`, a backslash or a
/// glob in a folder name cannot be expanded here, so the word is refused.
fn include_path(word: &str, home: Option<&Path>) -> Result<PathBuf, NetFault> {
    let refuse = || NetFault::Config(PathBuf::from(word));
    let (dirs, name) = word.rsplit_once('/').unwrap_or(("", word));
    if word.contains(['%', '$', '\\', '[']) || dirs.contains(['*', '?']) {
        return Err(refuse());
    }
    if let Some(rest) = word.strip_prefix("~/") {
        Ok(home.ok_or_else(refuse)?.join(rest))
    } else if word.starts_with('~') || name.is_empty() {
        Err(refuse())
    } else if word.starts_with('/') {
        Ok(PathBuf::from(word))
    } else {
        Ok(home.ok_or_else(refuse)?.join(".ssh").join(word))
    }
}

/// The files an `Include` line names: a literal path is kept even when it
/// does not exist (it could be planted), a pattern gives what it matches now
/// and its folder, which is judged as well. A pattern that cannot be listed
/// or a word that cannot be expanded is an error.
fn includes(text: &str, home: Option<&Path>) -> Result<Vec<PathBuf>, NetFault> {
    let mut found = Vec::new();
    for line in text.lines().map(str::trim) {
        let rest = line.get(..7).filter(|k| k.eq_ignore_ascii_case("include"));
        let args = rest
            .and_then(|_| line.get(7..))
            .filter(|a| a.starts_with(char::is_whitespace) || a.starts_with('='));
        let Some(args) = args.map(|a| a.trim_start_matches(['=', ' ', '\t'])) else {
            continue;
        };
        let words = split_words(args).ok_or_else(|| NetFault::Config(PathBuf::from(args)))?;
        for word in words {
            let path = include_path(&word, home)?;
            let name = path.file_name().map(|n| n.as_bytes().to_vec());
            let name = name.unwrap_or_default();
            if !name.contains(&b'*') && !name.contains(&b'?') {
                found.push(path);
                continue;
            }
            let dir = path.parent().unwrap_or(Path::new("/"));
            found.push(dir.to_path_buf());
            match std::fs::read_dir(dir) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(NetFault::Config(dir.to_path_buf())),
                Ok(entries) => {
                    let mut hits = Vec::new();
                    for entry in entries {
                        let entry = entry.map_err(|_| NetFault::Config(dir.to_path_buf()))?;
                        if glob(&name, entry.file_name().as_bytes()) {
                            hits.push(entry.path());
                        }
                    }
                    hits.sort();
                    found.extend(hits);
                }
            }
        }
    }
    Ok(found)
}

/// Every file ssh would read through `-F <user config>`: that file (when there
/// is one) and each `Include`, followed to a bounded depth. Missing files stay
/// in the list; the system config is not read with `-F` (ssh(1)), so it is
/// not listed. It fails closed: past the caps, an unreadable or non-UTF-8
/// file, or an include that cannot be expanded is a [`NetFault::Config`].
pub fn ssh_config_files(
    user: Option<&Path>,
    home: Option<&Path>,
) -> Result<Vec<PathBuf>, NetFault> {
    let mut queue: Vec<(PathBuf, usize)> = user.map(|u| (u.to_path_buf(), 0)).into_iter().collect();
    let (mut seen, mut files) = (HashSet::new(), Vec::new());
    while let Some((file, depth)) = queue.pop() {
        if !seen.insert(file.clone()) {
            continue;
        }
        if files.len() >= MAX_FILES {
            return Err(NetFault::Config(file));
        }
        let bad = || NetFault::Config(file.clone());
        match std::fs::metadata(&file) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                let text = std::fs::read_to_string(&file).map_err(|_| bad())?;
                let found = includes(&text, home)?;
                if depth >= MAX_DEPTH && !found.is_empty() {
                    return Err(bad());
                }
                queue.extend(found.into_iter().map(|f| (f, depth + 1)));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(bad()),
        }
        files.push(file);
    }
    Ok(files)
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

/// The files `ssh -G` names (known-hosts files and the agent socket): an
/// absolute path as it is, `~/` against the passwd `home`. A token, `~user`
/// or a `~/` without a home cannot be judged, so it is refused.
pub fn files_named_by(text: &str, home: Option<&Path>) -> Result<Vec<PathBuf>, NetFault> {
    const KEYS: [&str; 3] = [
        "userknownhostsfile",
        "globalknownhostsfile",
        "identityagent",
    ];
    let mut files = Vec::new();
    for (_, value) in text
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(key, _)| KEYS.contains(key))
    {
        for word in value.split_whitespace() {
            let refuse = || NetFault::Config(PathBuf::from(word));
            if word.contains(['%', '$']) || (word.starts_with('~') && !word.starts_with("~/")) {
                return Err(refuse());
            } else if let Some(rest) = word.strip_prefix("~/") {
                files.push(home.ok_or_else(refuse)?.join(rest));
            } else if word.starts_with('/') {
                files.push(PathBuf::from(word));
            }
        }
    }
    Ok(files)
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

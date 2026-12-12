//! Remote git (#973), the pure policy: which URL, which words and which
//! environment the one unjailed network step may use, and how its failures
//! read. Nothing here spawns a process or reads a file.

use std::path::{Path, PathBuf};

use super::{FIXED_BASES, GitDir, base, check_branch};
use url::RemoteUrl;

#[cfg(test)]
pub(crate) mod assume;
pub mod env;
pub mod notice;
pub mod resolve;
pub mod url;

/// Most entries looked at under `objects/` for a link.
pub const OBJECTS_WALK_MAX: usize = 500_000;

/// The name of the remote in the scratch repo.
pub const REMOTE: &str = "lbx";
/// Where the network fetch lands in the scratch repo.
const INCOMING: &str = "refs/lbx/in";

/// What a remote tool does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RemoteOp {
    Fetch,
    Pull,
    Push,
}

/// Why an argument was refused. Content-free: it goes to a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Branch,
    Sha,
    Protected,
    Path,
}

impl Refusal {
    /// The text sent back to the model.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Branch => "not a plain branch name for a remote call",
            Self::Sha => "not a full commit id",
            Self::Protected => "the branch is protected: push from another branch",
            Self::Path => "invalid scratch path",
        }
    }
}

/// An absolute path that git cannot read as an option or a transport: UTF-8,
/// no control character, no `..`, no `::`, not starting with `-`. The scratch
/// and the object store go into argv and files only as this.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SafePath(String);

impl SafePath {
    pub fn new(path: &Path) -> Result<Self, Refusal> {
        let text = path.to_str().filter(|t| {
            path.is_absolute()
                && !t.starts_with('-')
                && !t.contains("::")
                && !t.chars().any(char::is_control)
                && !path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
        });
        text.map(|t| Self(t.to_owned())).ok_or(Refusal::Path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

/// A branch that [`check_push_branch`] let through: the only value
/// [`push_argv`] takes, so a protected name has no push argv at all.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PushBranch(String);

impl PushBranch {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The `-c` settings in front of every unjailed call. They come after the
/// global config, so they win. `credential.helper` is deliberately not reset:
/// the scratch has none, so only the system and global helpers apply, which is
/// how the user's credentials reach the remote. The cost: a helper that is
/// configured globally runs with the user's rights on every network step.
pub const NET_HARDENING: [&str; 31] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.pager=cat",
    "core.askPass=",
    "core.alternateRefsCommand=true",
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.ssh.allow=always",
    "transfer.fsckObjects=true",
    "fetch.fsckObjects=true",
    "gc.auto=0",
    "maintenance.auto=false",
    "fetch.writeCommitGraph=false",
    "fetch.prune=false",
    "fetch.recurseSubmodules=false",
    "submodule.recurse=false",
    "push.recurseSubmodules=no",
    "push.followTags=false",
    "push.gpgSign=false",
    "push.pushOption=",
    "http.followRedirects=false",
    "http.extraHeader=",
    "http.cookieFile=",
    "core.commitGraph=false",
    "core.multiPackIndex=false",
    "pack.useBitmaps=false",
    "core.useReplaceRefs=false",
    "ssh.variant=ssh",
    "pack.readReverseIndex=false",
    "fetch.unpackLimit=1",
    "transfer.unpackLimit=1",
];

/// The start of every unjailed argv: the hardening, no pager, the scratch.
pub fn net_base(scratch: &SafePath) -> Vec<String> {
    let mut argv = Vec::new();
    for setting in NET_HARDENING {
        argv.extend(["-c".to_owned(), setting.to_owned()]);
    }
    argv.push("--no-pager".to_owned());
    argv.push(format!("--git-dir={}", scratch.as_str()));
    argv
}

/// `words` after `base`.
fn join(mut base: Vec<String>, words: &[&str]) -> Vec<String> {
    base.extend(words.iter().map(|w| (*w).to_owned()));
    base
}

/// A full object name: 40 (sha1) or 64 (sha256) lower-case hex digits.
pub fn check_sha(sha: &str) -> Result<(), Refusal> {
    let hex = sha
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if hex && matches!(sha.len(), 40 | 64) {
        Ok(())
    } else {
        Err(Refusal::Sha)
    }
}

/// A plain branch name that cannot read as a ref outside `refs/heads/`.
fn check_name(name: &str) -> Result<(), Refusal> {
    let ok = check_branch(name).is_ok() && !name.starts_with("refs/");
    if ok { Ok(()) } else { Err(Refusal::Branch) }
}

/// Deploy branches a push never sends to, next to the base branches.
const DEPLOY_BRANCHES: [&str; 5] = ["prod", "production", "stable", "staging", "gh-pages"];

/// The branch a push may send: a plain name that no base branch protects,
/// compared ignoring ASCII case (`Main` is `main` on a case-insensitive
/// remote). `known` holds the `origin/HEAD` target, `init.defaultBranch` and
/// the like.
pub fn check_push_branch(name: &str, known: &[&str]) -> Result<PushBranch, Refusal> {
    check_name(name)?;
    let protected = FIXED_BASES
        .iter()
        .chain(&DEPLOY_BRANCHES)
        .chain(known)
        .any(|p| p.eq_ignore_ascii_case(name));
    if protected {
        Err(Refusal::Protected)
    } else {
        Ok(PushBranch(name.to_owned()))
    }
}

/// The config files and command line the scratch repo reads.
pub fn origins_argv(scratch: &SafePath) -> Vec<String> {
    join(
        net_base(scratch),
        &["config", "--show-origin", "-z", "--list"],
    )
}

/// The URL the run will use, after the global `insteadOf`; with `push` the
/// push URL (exactly one value is expected).
pub fn get_url_argv(scratch: &SafePath, push: bool) -> Vec<String> {
    let mut words = vec!["remote", "get-url"];
    if push {
        words.push("--push");
    }
    words.extend(["--all", REMOTE]);
    join(net_base(scratch), &words)
}

/// The `http.proxy` git would use for `url` (`http.<url>.proxy` included):
/// exit 1 and no text when there is none.
pub fn proxy_argv(scratch: &SafePath, url: &RemoteUrl) -> Vec<String> {
    join(
        net_base(scratch),
        &["config", "--get-urlmatch", "http.proxy", url.as_str()],
    )
}

/// The network fetch of one branch into the scratch repo.
pub fn fetch_argv(scratch: &SafePath, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let spec = format!("+refs/heads/{branch}:{INCOMING}");
    let words = [
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--end-of-options",
        REMOTE,
        &spec,
    ];
    Ok(join(net_base(scratch), &words))
}

/// The commit the network fetch brought.
pub fn fetched_sha_argv(scratch: &SafePath) -> Vec<String> {
    let rev = format!("{INCOMING}^{{commit}}");
    join(
        net_base(scratch),
        &["rev-parse", "--verify", "--quiet", &rev],
    )
}

/// The branch the server calls its default.
pub fn ls_remote_argv(scratch: &SafePath) -> Vec<String> {
    join(
        net_base(scratch),
        &["ls-remote", "--symref", "--end-of-options", REMOTE, "HEAD"],
    )
}

/// Pushes one commit to one branch: no `+`, no tags, no delete.
pub fn push_argv(
    scratch: &SafePath,
    sha: &str,
    branch: &PushBranch,
) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let spec = format!("{sha}:refs/heads/{}", branch.as_str());
    let words = [
        "push",
        "--porcelain",
        "--no-verify",
        "--no-follow-tags",
        "--no-signed",
        "--no-recurse-submodules",
        "--end-of-options",
        REMOTE,
        &spec,
    ];
    Ok(join(net_base(scratch), &words))
}

/// The jailed fetch from the scratch repo into `refs/remotes/origin/<branch>`.
/// `protocol.file` is allowed for this call only.
pub fn import_argv(dir: &GitDir, scratch: &SafePath, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let (from, spec) = (
        scratch.as_str().to_owned(),
        format!("+{INCOMING}:refs/remotes/origin/{branch}"),
    );
    let words = [
        "-c",
        "protocol.file.allow=always",
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--end-of-options",
        &from,
        &spec,
    ];
    Ok(join(base(dir), &words))
}

/// The jailed fast-forward to the fetched commit.
pub fn merge_argv(dir: &GitDir, sha: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let words = [
        "merge",
        "--ff-only",
        "--no-edit",
        "--no-autostash",
        "--no-stat",
        "--end-of-options",
        sha,
    ];
    Ok(join(base(dir), &words))
}

/// The files of the scratch repo, by relative path: lazarobox writes them
/// byte by byte, so `git init` never reads a template or the global config.
/// `objects` is the real, canonical object store, read through alternates;
/// `haves` are the commits already known, seeded as `refs/lbx/have-N`.
pub fn scratch_files(
    url: &RemoteUrl,
    push_url: Option<&RemoteUrl>,
    objects: &SafePath,
    sha256: bool,
    haves: &[String],
) -> Result<Vec<(PathBuf, String)>, Refusal> {
    let len = if sha256 { 64 } else { 40 };
    for sha in haves {
        check_sha(sha)?;
        if sha.len() != len {
            return Err(Refusal::Sha);
        }
    }
    let version = u8::from(sha256);
    let mut config = format!("[core]\n\trepositoryformatversion = {version}\n\tbare = true\n");
    if sha256 {
        config.push_str("[extensions]\n\tobjectformat = sha256\n");
    }
    config.push_str(&format!(
        "[remote \"{REMOTE}\"]\n\turl = \"{}\"\n",
        url.as_str()
    ));
    if let Some(push) = push_url {
        config.push_str(&format!("\tpushurl = \"{}\"\n", push.as_str()));
    }
    let mut files = vec![
        (PathBuf::from("HEAD"), format!("ref: refs/heads/{REMOTE}\n")),
        (PathBuf::from("config"), config),
        (
            PathBuf::from("objects/info/alternates"),
            format!("{}\n", objects.as_str()),
        ),
    ];
    for (n, sha) in haves.iter().enumerate() {
        files.push((
            PathBuf::from(format!("refs/lbx/have-{n}")),
            format!("{sha}\n"),
        ));
    }
    Ok(files)
}

/// Why the config of the scratch repo is not safe to use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OriginError {
    /// The listing is empty or not `origin NUL entry NUL` pairs.
    Malformed,
    /// A source other than a file or the command line.
    Source,
    /// A relative `file:` origin, or a relative include path.
    Relative,
    /// A config file or include path in a place a worker can write.
    Writable,
}

/// Checks the output of [`origins_argv`] (`config --show-origin -z --list`):
/// every origin is a `file:` with an absolute path outside every `writable`
/// place (links resolved, so a link into one counts) or the command line.
/// Includes are listed with their own origin, so a loaded include is covered;
/// an include that names a file that does not exist yet is skipped by git, so
/// the VALUE of every `include.path` and `includeIf.*.path` is judged too: it
/// must be absolute (`~/` is read against `home`) and outside every place.
///
/// Limits: this is a check at one moment. A worker can still write a file
/// between the check and the run, in a place the sandbox grants it; the
/// writable places must therefore cover every grant of the jail. It also
/// assumes the run uses the allowlisted environment of `net_env`: another
/// `GIT_CONFIG_*` or `HOME` would read files this listing never saw.
pub fn check_origins(
    raw: &str,
    writable: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), OriginError> {
    let body = raw.strip_suffix('\0').filter(|b| !b.is_empty());
    let parts: Vec<&str> = body.ok_or(OriginError::Malformed)?.split('\0').collect();
    if !parts.len().is_multiple_of(2) {
        return Err(OriginError::Malformed);
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let places: Vec<PathBuf> = writable.iter().flat_map(|w| [w.clone(), real(w)]).collect();
    let under = |p: &Path| {
        let resolved = real(p);
        places
            .iter()
            .any(|w| p.starts_with(w) || resolved.starts_with(w))
    };
    let judge = |path: &Path| match (path.is_absolute(), under(path)) {
        (false, _) => Err(OriginError::Relative),
        (true, true) => Err(OriginError::Writable),
        (true, false) => Ok(()),
    };
    for pair in parts.chunks(2) {
        if pair[0] != "command line:" {
            let file = pair[0].strip_prefix("file:").ok_or(OriginError::Source)?;
            judge(Path::new(file))?;
        }
        let (key, value) = pair[1].split_once('\n').unwrap_or((pair[1], ""));
        let key = key.to_ascii_lowercase();
        if key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path")) {
            let path = match value.strip_prefix("~/") {
                Some(rest) => home.map(|h| h.join(rest)).unwrap_or_default(),
                None => PathBuf::from(value),
            };
            judge(&path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::git::remote::url::check_url;

    const SHA: &str = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";

    fn scratch() -> SafePath {
        SafePath::new(Path::new("/run/user/1000/lazarobox-run/gitnet-1")).unwrap()
    }

    fn url() -> RemoteUrl {
        check_url("https://example.com/o/r.git").unwrap()
    }

    fn branch(name: &str) -> PushBranch {
        check_push_branch(name, &[]).unwrap()
    }

    fn pos(argv: &[String], word: &str) -> usize {
        argv.iter()
            .position(|a| a == word)
            .unwrap_or_else(|| panic!("{word} missing in {argv:?}"))
    }

    fn net_argvs() -> Vec<Vec<String>> {
        let s = scratch();
        vec![
            origins_argv(&s),
            get_url_argv(&s, false),
            get_url_argv(&s, true),
            fetch_argv(&s, "feat/x").unwrap(),
            fetched_sha_argv(&s),
            ls_remote_argv(&s),
            push_argv(&s, SHA, &branch("feat/x")).unwrap(),
        ]
    }

    // Spec (git-remote, push) and review W1: the protected names, whatever the
    // case, are refused; a name that only looks like one is not.
    #[test]
    fn protected_names_refused_ignoring_case() {
        for name in [
            "main", "master", "develop", "trunk", "Main", "MASTER", "Develop", "TrUnK", "release",
            "RELEASE", "Release",
        ] {
            assert_eq!(
                check_push_branch(name, &["release"]),
                Err(Refusal::Protected),
                "{name}"
            );
        }
        assert_eq!(check_push_branch("main", &[]), Err(Refusal::Protected));
        for name in ["feature/x", "main-2", "x/main", "mainline"] {
            assert_eq!(
                check_push_branch(name, &["release"]).unwrap().as_str(),
                name
            );
        }
        assert_eq!(
            check_push_branch("release", &[]).unwrap().as_str(),
            "release"
        );
    }

    // Spec (git-remote, push): forbidden forms cannot be built; and review W1:
    // push_argv only takes a `PushBranch`, so a protected name has no argv.
    #[test]
    fn forbidden_push_forms_unbuildable() {
        let s = scratch();
        for name in ["HEAD", "-f", "+main", "refs/tags/v1", "", ":main", "a b"] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Branch),
                "{name:?}"
            );
        }
        for name in ["main", "Main", "MASTER"] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Protected),
                "{name:?}"
            );
        }
        for sha in [
            "",
            ":main",
            "HEAD",
            "+1a2b",
            &SHA[..39],
            "G".repeat(40).as_str(),
        ] {
            assert_eq!(
                push_argv(&s, sha, &branch("feat/x")),
                Err(Refusal::Sha),
                "{sha:?}"
            );
        }
        assert!(push_argv(&s, &"a".repeat(64), &branch("feat/x")).is_ok());
        let refspec = format!("{SHA}:refs/heads/feat/x");
        let argv = push_argv(&s, SHA, &branch("feat/x")).unwrap();
        assert_eq!(argv.last(), Some(&refspec));
    }

    #[test]
    fn argv_never_force_tags_delete_mirror_all() {
        let mut all = net_argvs();
        all.push(import_argv(&gd(), &scratch(), "feat/x").unwrap());
        all.push(merge_argv(&gd(), SHA).unwrap());
        for argv in &all {
            assert!(argv.len() > 4, "{argv:?}");
            for word in [
                "--force",
                "--force-with-lease",
                "-f",
                "--tags",
                "--delete",
                "-d",
                "--mirror",
                "--prune",
                "--follow-tags",
            ] {
                assert!(!argv.iter().any(|a| a == word), "{word} in {argv:?}");
            }
        }
        // `get-url --all` lists URLs; on a push or fetch `--all` would widen it.
        for argv in all.iter().filter(|a| !a.contains(&"get-url".to_owned())) {
            assert!(!argv.iter().any(|a| a == "--all"), "{argv:?}");
        }
        let push = push_argv(&scratch(), SHA, &branch("feat/x")).unwrap();
        assert!(!push.iter().any(|a| a.starts_with('+')), "{push:?}");
        assert!(push.iter().any(|a| a == "--no-verify"));
    }

    fn gd() -> GitDir {
        GitDir::new("/home/u/repo/.git", "/home/u/repo/.git").unwrap()
    }

    #[test]
    fn net_base_has_every_forced_c() {
        let base = net_base(&scratch());
        assert_eq!(NET_HARDENING.len(), 31);
        for setting in NET_HARDENING {
            assert!(
                base.windows(2).any(|w| w[0] == "-c" && w[1] == setting),
                "{setting}"
            );
        }
        for forced in [
            "core.hooksPath=/dev/null",
            "core.alternateRefsCommand=true",
            "transfer.fsckObjects=true",
            "gc.auto=0",
            "maintenance.auto=false",
            "core.fsmonitor=false",
            "core.askPass=",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
        let n = base.len();
        assert_eq!(base[n - 2], "--no-pager");
        assert_eq!(base[n - 1], format!("--git-dir={}", scratch().as_str()));
        assert!(
            !NET_HARDENING
                .iter()
                .any(|s| s.starts_with("credential.helper"))
        );
    }

    // Review W7: no redirect, no planted header or cookie, no object helpers
    // that a hostile pack or the borrowed store could steer.
    #[test]
    fn hardening_covers_http_and_object_helpers() {
        for forced in [
            "http.followRedirects=false",
            "http.extraHeader=",
            "http.cookieFile=",
            "core.commitGraph=false",
            "core.multiPackIndex=false",
            "pack.useBitmaps=false",
            "core.useReplaceRefs=false",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
        assert!(!NET_HARDENING.contains(&"http.followRedirects=initial"));
    }

    // Review W3/W7: pack parsing and unpacking stay in the scratch's reach.
    #[test]
    fn hardening_limits_unpacking_and_reverse_index() {
        for forced in [
            "pack.readReverseIndex=false",
            "fetch.unpackLimit=1",
            "transfer.unpackLimit=1",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
    }

    #[test]
    fn deploy_branches_are_protected_ignoring_case() {
        for name in [
            "prod",
            "production",
            "stable",
            "staging",
            "gh-pages",
            "Prod",
            "GH-Pages",
            "STAGING",
        ] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Protected),
                "{name}"
            );
        }
        assert!(check_push_branch("production-fix", &[]).is_ok());
    }

    #[test]
    fn allow_never_precedes_https_ssh() {
        let at = |s: &str| NET_HARDENING.iter().position(|h| *h == s).unwrap();
        let never = at("protocol.allow=never");
        assert!(never < at("protocol.https.allow=always"));
        assert!(never < at("protocol.ssh.allow=always"));
    }

    #[test]
    fn end_of_options_before_urls() {
        let s = scratch();
        let end = |argv: &[String], after: &str| {
            assert!(pos(argv, "--end-of-options") < pos(argv, after), "{argv:?}");
        };
        end(&fetch_argv(&s, "feat/x").unwrap(), REMOTE);
        end(&ls_remote_argv(&s), REMOTE);
        end(&push_argv(&s, SHA, &branch("feat/x")).unwrap(), REMOTE);
        end(&import_argv(&gd(), &s, "feat/x").unwrap(), s.as_str());
        end(&merge_argv(&gd(), SHA).unwrap(), SHA);
        let fetch = fetch_argv(&s, "feat/x").unwrap();
        assert_eq!(fetch.last().unwrap(), "+refs/heads/feat/x:refs/lbx/in");
        let import = import_argv(&gd(), &s, "feat/x").unwrap();
        assert_eq!(
            import.last().unwrap(),
            "+refs/lbx/in:refs/remotes/origin/feat/x"
        );
        assert!(pos(&import, "protocol.file.allow=always") > pos(&import, "protocol.allow=never"));
        assert_eq!(fetch_argv(&s, "-f"), Err(Refusal::Branch));
        assert_eq!(merge_argv(&gd(), "--abort"), Err(Refusal::Sha));
    }

    // Review W9: a path that git could read as an option or a transport is
    // never built into an argv or a scratch file.
    #[test]
    fn safe_path_refuses_unsafe_forms() {
        for bad in [
            "rel/dir", "", "-x", "/a/../b", "/a/..", "/a::b", "ext::sh", "/a\nb", "/a\0b", "/a\tb",
        ] {
            assert_eq!(SafePath::new(Path::new(bad)), Err(Refusal::Path), "{bad:?}");
        }
        use std::os::unix::ffi::OsStrExt;
        let raw = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert_eq!(SafePath::new(raw), Err(Refusal::Path));
        let ok = SafePath::new(Path::new("/run/user/1000/x-1/.git")).unwrap();
        assert_eq!(ok.as_str(), "/run/user/1000/x-1/.git");
        assert_eq!(ok.as_path(), Path::new("/run/user/1000/x-1/.git"));
    }

    // A listing is `origin NUL key [NL value] NUL` per entry.
    fn entry(origin: &str, key: &str, value: Option<&str>) -> String {
        match value {
            Some(v) => format!("{origin}\0{key}\n{v}\0"),
            None => format!("{origin}\0{key}\0"),
        }
    }

    #[test]
    fn check_origins_accepts_file_and_command_line_only() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("gitconfig");
        std::fs::write(&cfg, "").unwrap();
        let line = |origin: &str| entry(origin, "core.x", Some("v"));
        let file = format!("file:{}", cfg.display());
        assert_eq!(check_origins(&line(&file), &[], None), Ok(()));
        assert_eq!(check_origins(&line("command line:"), &[], None), Ok(()));
        let both = format!("{}{}", line(&file), line("command line:"));
        assert_eq!(check_origins(&both, &[], None), Ok(()));
        assert_eq!(
            check_origins(&entry(&file, "core.bare", None), &[], None),
            Ok(())
        );
        for other in ["standard input:", "blob:abc", "bogus"] {
            let r = check_origins(&line(other), &[], None);
            assert_eq!(r, Err(OriginError::Source), "{other}");
        }
        let cut = "file:/x\0core.x";
        assert_eq!(check_origins(cut, &[], None), Err(OriginError::Malformed));
    }

    // Review W5: an empty listing is not "nothing to check", and a relative
    // file origin has no place to be judged.
    #[test]
    fn empty_listing_and_relative_origin_refused() {
        assert_eq!(check_origins("", &[], None), Err(OriginError::Malformed));
        assert_eq!(check_origins("\0", &[], None), Err(OriginError::Malformed));
        let rel = entry("file:rel/config", "core.x", Some("v"));
        assert_eq!(check_origins(&rel, &[], None), Err(OriginError::Relative));
    }

    #[test]
    fn origin_inside_writable_place_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(work.join("cfg"), "").unwrap();
        std::fs::write(home.join("cfg"), "").unwrap();
        std::os::unix::fs::symlink(work.join("cfg"), home.join("link")).unwrap();
        let line = |p: &Path| entry(&format!("file:{}", p.display()), "core.x", Some("v"));
        let writable = [work.clone()];
        let check = |p: &Path| check_origins(&line(p), &writable, None);
        assert_eq!(check(&work.join("cfg")), Err(OriginError::Writable));
        assert_eq!(check(&home.join("link")), Err(OriginError::Writable));
        assert_eq!(check(&home.join("cfg")), Ok(()));
    }

    // Review W5: an include whose file does not exist yet is silently skipped,
    // so the PATH it names is judged too, not only the files that loaded.
    #[test]
    fn include_paths_judged_by_their_value() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let writable = [work.clone()];
        let origin = "command line:";
        let check = |key: &str, value: &str, home: Option<&Path>| {
            check_origins(&entry(origin, key, Some(value)), &writable, home)
        };
        let planted = work.join("later.cfg").display().to_string();
        let fine = home.join("fine.cfg").display().to_string();
        for key in [
            "include.path",
            "INCLUDE.path",
            "includeIf.gitdir:/home/u/.path",
            "includeif.hasconfig:remote.*.url:*.example.com.path",
        ] {
            assert_eq!(
                check(key, &planted, None),
                Err(OriginError::Writable),
                "{key}"
            );
            assert_eq!(
                check(key, "rel/x.cfg", None),
                Err(OriginError::Relative),
                "{key}"
            );
            assert_eq!(check(key, "", None), Err(OriginError::Relative), "{key}");
            assert_eq!(check(key, &fine, None), Ok(()), "{key}");
        }
        assert_eq!(
            check("include.path", "~/x.cfg", None),
            Err(OriginError::Relative)
        );
        assert_eq!(check("include.path", "~/x.cfg", Some(&home)), Ok(()));
        let in_work = check("include.path", "~/x.cfg", Some(&work));
        assert_eq!(in_work, Err(OriginError::Writable));
        assert_eq!(check("core.pathish", "rel", None), Ok(()));
        assert_eq!(check("include.pathx", "rel", None), Ok(()));
    }

    fn file<'a>(files: &'a [(PathBuf, String)], name: &str) -> &'a str {
        let hit = files.iter().find(|(p, _)| p == Path::new(name));
        &hit.unwrap_or_else(|| panic!("{name} missing in {files:?}"))
            .1
    }

    fn objects() -> SafePath {
        SafePath::new(Path::new("/r/.git/objects")).unwrap()
    }

    #[test]
    fn scratch_files_quoted_values() {
        let push = check_url("git@example.com:o/r.git").unwrap();
        let haves = vec![SHA.to_owned(), "f".repeat(40)];
        let files = scratch_files(&url(), Some(&push), &objects(), false, &haves).unwrap();
        assert_eq!(file(&files, "HEAD"), "ref: refs/heads/lbx\n");
        let config = file(&files, "config");
        assert!(
            config.contains("\trepositoryformatversion = 0\n\tbare = true\n"),
            "{config}"
        );
        assert!(
            config.contains("[remote \"lbx\"]\n\turl = \"https://example.com/o/r.git\"\n"),
            "{config}"
        );
        assert!(
            config.contains("\tpushurl = \"git@example.com:o/r.git\"\n"),
            "{config}"
        );
        assert!(!config.contains("objectformat"));
        assert_eq!(file(&files, "objects/info/alternates"), "/r/.git/objects\n");
        assert_eq!(file(&files, "refs/lbx/have-0"), format!("{SHA}\n"));
        assert_eq!(
            file(&files, "refs/lbx/have-1"),
            format!("{}\n", "f".repeat(40))
        );
        let bare = scratch_files(&url(), None, &objects(), false, &[]).unwrap();
        assert!(!file(&bare, "config").contains("pushurl"));
        assert_eq!(bare.len(), 3);
        let r = scratch_files(&url(), None, &objects(), false, &["zz".to_owned()]);
        assert_eq!(r, Err(Refusal::Sha));
    }

    // Review W9: a have must be as long as the object format says.
    #[test]
    fn haves_match_the_object_format() {
        let (long, short) = ("a".repeat(64), "a".repeat(40));
        let sha1_long = scratch_files(&url(), None, &objects(), false, std::slice::from_ref(&long));
        assert_eq!(sha1_long, Err(Refusal::Sha));
        let sha256_short =
            scratch_files(&url(), None, &objects(), true, std::slice::from_ref(&short));
        assert_eq!(sha256_short, Err(Refusal::Sha));
        assert!(scratch_files(&url(), None, &objects(), true, &[long]).is_ok());
        assert!(scratch_files(&url(), None, &objects(), false, &[short]).is_ok());
    }

    #[test]
    fn scratch_files_sha256_format() {
        let files = scratch_files(&url(), None, &objects(), true, &[]).unwrap();
        let config = file(&files, "config");
        assert!(config.contains("repositoryformatversion = 1"), "{config}");
        assert!(
            config.contains("[extensions]\n\tobjectformat = sha256\n"),
            "{config}"
        );
        let sha1 = scratch_files(&url(), None, &objects(), false, &[]).unwrap();
        assert!(!file(&sha1, "config").contains("extensions"));
    }
}

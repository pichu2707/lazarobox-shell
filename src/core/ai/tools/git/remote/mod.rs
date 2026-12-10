//! Remote git (#973), the pure policy: which URL, which words and which
//! environment the one unjailed network step may use, and how its failures
//! read. Nothing here spawns a process or reads a file.

use std::path::{Path, PathBuf};

use super::{GitDir, base, check_branch, is_protected};
use url::RemoteUrl;

#[cfg(test)]
mod assume;
pub mod env;
pub mod notice;
pub mod url;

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

/// The `-c` settings in front of every unjailed call. They come after the
/// global config, so they win. `credential.helper` is not reset: the scratch
/// has none, so only the system and global helpers apply.
pub const NET_HARDENING: [&str; 21] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.pager=cat",
    "core.askPass=",
    "core.alternateRefsCommand=true",
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.ssh.allow=always",
    "transfer.fsckObjects=true",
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
    "http.followRedirects=initial",
    "ssh.variant=ssh",
];

/// The start of every unjailed argv: the hardening, no pager, the scratch.
pub fn net_base(scratch: &Path) -> Vec<String> {
    let mut argv = Vec::new();
    for setting in NET_HARDENING {
        argv.extend(["-c".to_owned(), setting.to_owned()]);
    }
    argv.push("--no-pager".to_owned());
    argv.push(format!("--git-dir={}", scratch.display()));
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

/// The branch a push may send: a plain name that no base branch protects.
/// `known` holds the `origin/HEAD` target, `init.defaultBranch` and the like.
pub fn check_push_branch(name: &str, known: &[&str]) -> Result<(), Refusal> {
    check_name(name)?;
    if is_protected(name, known) {
        Err(Refusal::Protected)
    } else {
        Ok(())
    }
}

/// The config files and command line the scratch repo reads.
pub fn origins_argv(scratch: &Path) -> Vec<String> {
    join(
        net_base(scratch),
        &["config", "--show-origin", "--name-only", "-z", "--list"],
    )
}

/// The URL the run will use, after the global `insteadOf`; with `push` the
/// push URL (exactly one value is expected).
pub fn get_url_argv(scratch: &Path, push: bool) -> Vec<String> {
    let mut words = vec!["remote", "get-url"];
    if push {
        words.push("--push");
    }
    words.extend(["--all", REMOTE]);
    join(net_base(scratch), &words)
}

/// The network fetch of one branch into the scratch repo.
pub fn fetch_argv(scratch: &Path, branch: &str) -> Result<Vec<String>, Refusal> {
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
pub fn fetched_sha_argv(scratch: &Path) -> Vec<String> {
    let rev = format!("{INCOMING}^{{commit}}");
    join(
        net_base(scratch),
        &["rev-parse", "--verify", "--quiet", &rev],
    )
}

/// The branch the server calls its default.
pub fn ls_remote_argv(scratch: &Path) -> Vec<String> {
    join(
        net_base(scratch),
        &["ls-remote", "--symref", "--end-of-options", REMOTE, "HEAD"],
    )
}

/// Pushes one commit to one branch: no `+`, no tags, no delete.
pub fn push_argv(scratch: &Path, sha: &str, branch: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    check_name(branch)?;
    let spec = format!("{sha}:refs/heads/{branch}");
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
pub fn import_argv(dir: &GitDir, scratch: &Path, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let (from, spec) = (
        scratch.display().to_string(),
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
    objects: &Path,
    sha256: bool,
    haves: &[String],
) -> Result<Vec<(PathBuf, String)>, Refusal> {
    let objects = objects
        .to_str()
        .filter(|p| objects.is_absolute() && !p.contains(['\n', '\0']))
        .ok_or(Refusal::Path)?;
    haves.iter().try_for_each(|sha| check_sha(sha))?;
    let version = if sha256 { 1 } else { 0 };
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
            format!("{objects}\n"),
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
    /// The listing is not `origin NUL name NUL` pairs.
    Malformed,
    /// A source other than a file or the command line.
    Source,
    /// A config file in a place a worker can write.
    Writable,
}

/// Checks the output of [`origins_argv`]: every origin is a `file:` outside
/// every `writable` place (links resolved, so a link into one counts) or the
/// command line. Includes are listed with their own origin, so they are covered.
pub fn check_origins(raw: &str, writable: &[PathBuf]) -> Result<(), OriginError> {
    let Some(body) = raw.strip_suffix('\0') else {
        return if raw.is_empty() {
            Ok(())
        } else {
            Err(OriginError::Malformed)
        };
    };
    let parts: Vec<&str> = body.split('\0').collect();
    if !parts.len().is_multiple_of(2) {
        return Err(OriginError::Malformed);
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let places: Vec<PathBuf> = writable.iter().flat_map(|w| [w.clone(), real(w)]).collect();
    for origin in parts.iter().step_by(2) {
        if *origin == "command line:" {
            continue;
        }
        let path = origin.strip_prefix("file:").ok_or(OriginError::Source)?;
        let (path, resolved) = (Path::new(path), real(Path::new(path)));
        if places
            .iter()
            .any(|w| path.starts_with(w) || resolved.starts_with(w))
        {
            return Err(OriginError::Writable);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::git::remote::url::check_url;

    const SHA: &str = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";

    fn scratch() -> PathBuf {
        PathBuf::from("/run/user/1000/lazarobox-run/gitnet-1")
    }

    fn url() -> RemoteUrl {
        check_url("https://example.com/o/r.git").unwrap()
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
            push_argv(&s, SHA, "feat/x").unwrap(),
        ]
    }

    // Spec (git-remote, push): the five refused names.
    #[test]
    fn protected_branches_five() {
        for name in ["main", "master", "develop", "trunk", "release"] {
            assert_eq!(
                check_push_branch(name, &["release"]),
                Err(Refusal::Protected)
            );
        }
        assert_eq!(check_push_branch("feature/x", &["release"]), Ok(()));
        assert_eq!(check_push_branch("release", &[]), Ok(()));
    }

    // Spec (git-remote, push): forbidden forms cannot be built.
    #[test]
    fn forbidden_push_forms_unbuildable() {
        let s = scratch();
        for branch in ["HEAD", "-f", "+main", "refs/tags/v1", "", ":main", "a b"] {
            assert_eq!(
                push_argv(&s, SHA, branch),
                Err(Refusal::Branch),
                "{branch:?}"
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
            assert_eq!(push_argv(&s, sha, "feat/x"), Err(Refusal::Sha), "{sha:?}");
        }
        assert!(push_argv(&s, &"a".repeat(64), "feat/x").is_ok());
        let refspec = format!("{SHA}:refs/heads/feat/x");
        assert_eq!(push_argv(&s, SHA, "feat/x").unwrap().last(), Some(&refspec));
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
        let push = push_argv(&scratch(), SHA, "feat/x").unwrap();
        assert!(!push.iter().any(|a| a.starts_with('+')), "{push:?}");
        assert!(push.iter().any(|a| a == "--no-verify"));
    }

    fn gd() -> GitDir {
        GitDir::new("/home/u/repo/.git", "/home/u/repo/.git").unwrap()
    }

    #[test]
    fn net_base_has_every_forced_c() {
        let base = net_base(&scratch());
        assert_eq!(NET_HARDENING.len(), 21);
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
        assert_eq!(base[n - 1], format!("--git-dir={}", scratch().display()));
        assert!(
            !NET_HARDENING
                .iter()
                .any(|s| s.starts_with("credential.helper"))
        );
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
        end(&push_argv(&s, SHA, "feat/x").unwrap(), REMOTE);
        end(
            &import_argv(&gd(), &s, "feat/x").unwrap(),
            &s.display().to_string(),
        );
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

    #[test]
    fn check_origins_accepts_file_and_command_line_only() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("gitconfig");
        std::fs::write(&cfg, "").unwrap();
        let line = |origin: &str| format!("{origin}\0core.x\0");
        let file = format!("file:{}", cfg.display());
        assert_eq!(check_origins(&line(&file), &[]), Ok(()));
        assert_eq!(check_origins(&line("command line:"), &[]), Ok(()));
        let both = format!("{}{}", line(&file), line("command line:"));
        assert_eq!(check_origins(&both, &[]), Ok(()));
        for other in ["standard input:", "blob:abc", "bogus"] {
            assert_eq!(
                check_origins(&line(other), &[]),
                Err(OriginError::Source),
                "{other}"
            );
        }
        assert_eq!(
            check_origins("file:/x\0core.x", &[]),
            Err(OriginError::Malformed)
        );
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
        let line = |p: &Path| format!("file:{}\0core.x\0", p.display());
        let writable = [work.clone()];
        assert_eq!(
            check_origins(&line(&work.join("cfg")), &writable),
            Err(OriginError::Writable)
        );
        assert_eq!(
            check_origins(&line(&home.join("link")), &writable),
            Err(OriginError::Writable)
        );
        assert_eq!(check_origins(&line(&home.join("cfg")), &writable), Ok(()));
    }

    fn file<'a>(files: &'a [(PathBuf, String)], name: &str) -> &'a str {
        let hit = files.iter().find(|(p, _)| p == Path::new(name));
        &hit.unwrap_or_else(|| panic!("{name} missing in {files:?}"))
            .1
    }

    #[test]
    fn scratch_files_quoted_values() {
        let push = check_url("git@example.com:o/r.git").unwrap();
        let haves = vec![SHA.to_owned(), "f".repeat(40)];
        let files = scratch_files(
            &url(),
            Some(&push),
            Path::new("/r/.git/objects"),
            false,
            &haves,
        )
        .unwrap();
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
        let bare = scratch_files(&url(), None, Path::new("/r/.git/objects"), false, &[]).unwrap();
        assert!(!file(&bare, "config").contains("pushurl"));
        assert_eq!(bare.len(), 3);
        for objects in ["rel/objects", "/r/o\nbjects"] {
            let r = scratch_files(&url(), None, Path::new(objects), false, &[]);
            assert_eq!(r, Err(Refusal::Path), "{objects:?}");
        }
        let r = scratch_files(
            &url(),
            None,
            Path::new("/r/objects"),
            false,
            &["zz".to_owned()],
        );
        assert_eq!(r, Err(Refusal::Sha));
    }

    #[test]
    fn scratch_files_sha256_format() {
        let files = scratch_files(&url(), None, Path::new("/r/.git/objects"), true, &[]).unwrap();
        let config = file(&files, "config");
        assert!(config.contains("repositoryformatversion = 1"), "{config}");
        assert!(
            config.contains("[extensions]\n\tobjectformat = sha256\n"),
            "{config}"
        );
        let sha1 = scratch_files(&url(), None, Path::new("/r/.git/objects"), false, &[]).unwrap();
        assert!(!file(&sha1, "config").contains("extensions"));
    }
}

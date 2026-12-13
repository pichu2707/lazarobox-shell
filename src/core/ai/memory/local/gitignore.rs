//! Keeps `.lzr/` out of git. The entry goes to the repo's local `info/exclude`
//! (untracked, shared by every worktree), never to a tracked file: lazarobox's
//! own bookkeeping must not dirty the user's tree. It runs before `.lzr/` is
//! created, and only ever appends. The files are read with a bound and are
//! never followed through a link: `.git`, `.git/info` and `info/exclude` are
//! each checked, and a link is refused.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use ignore::{Match, gitignore::GitignoreBuilder};

use super::{NOTES_DIR, STORE_DIR};
use crate::runtime::bounded_read::{ReadError, read_regular};

/// The most bytes read from a rules file.
const RULES_CAP: u64 = 1024 * 1024;

/// What the edit did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GitignoreOutcome {
    AlreadyIgnored,
    /// A `!.lzr` line un-ignores it: the user shares the notes on purpose.
    Shared,
    /// The entry went to the local `info/exclude`.
    Excluded,
    /// The `info/exclude` edit failed or was refused.
    ExcludeFailed(String),
}

/// What a refused `.git` entry says: the layouts that are not followed.
const UNTRUSTED: &str = "the .git entry cannot be trusted (a link, a separate git folder or a nested submodule is not supported)";

impl GitignoreOutcome {
    /// The visible line, if the outcome has one: an edit or a failure. An
    /// ignored or shared folder, which the user chose, says nothing.
    pub fn line(&self) -> Option<String> {
        match self {
            Self::AlreadyIgnored | Self::Shared => None,
            Self::Excluded => Some(
                "added .lzr/ to .git/info/exclude (remove the entry to share memory through git)"
                    .to_owned(),
            ),
            Self::ExcludeFailed(reason) => Some(format!(
                "could not update .git/info/exclude: {reason}; .lzr/ may show as untracked; add .lzr/ to .gitignore or .git/info/exclude yourself"
            )),
        }
    }
}

/// The words for a read that failed.
fn reason(error: ReadError) -> String {
    match error {
        ReadError::TooLarge => "larger than 1 MiB",
        ReadError::NotRegular => "not a regular file",
        ReadError::Missing | ReadError::Unreadable => "cannot be read",
    }
    .to_owned()
}

/// Appends `entry` to the file at `path`. The open never follows a link and
/// never waits: a FIFO put there after the check fails with `ENXIO`.
fn append(path: &Path, entry: &str) -> Result<(), String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .and_then(|mut f| f.write_all(entry.as_bytes()))
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ENXIO | libc::ELOOP) => "not a regular file".to_owned(),
            _ => e.to_string(),
        })
}

/// The bytes of the regular file at `path`; `None` when it does not exist.
/// A link, a FIFO or any other kind of file is refused, and so is one over
/// [`RULES_CAP`].
fn read_rules(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(meta) if meta.is_file() => read_regular(path, RULES_CAP).map(Some).map_err(reason),
        Ok(_) => Err("not a regular file".to_owned()),
    }
}

/// The git folder of the repository at `root`, or why it is not used. A link
/// is never followed. Like the worktree rules in `workspace::memory_root`, a
/// `.git` file is believed only when it names a folder inside a real
/// `.git/modules/` or `.git/worktrees/`, and a `commondir` only when it is a
/// `.git` folder holding that git folder. A separate git folder
/// (`--separate-git-dir`) or a nested submodule is refused: the only proof a
/// layout like that could give is a back-link written by whoever wrote the
/// `.git` file, which is no proof at all, so refusing (with a notice that says
/// what to do) is the safe choice.
fn git_dir(root: &Path) -> Result<PathBuf, String> {
    let dot_git = root.join(".git");
    let meta = fs::symlink_metadata(&dot_git).map_err(|e| match e.kind() {
        ErrorKind::NotFound => "this is not a git repository".to_owned(),
        _ => e.to_string(),
    })?;
    if meta.is_dir() {
        return Ok(dot_git);
    }
    let untrusted = || UNTRUSTED.to_owned();
    if !meta.is_file() {
        return Err(untrusted());
    }
    let text = read_regular(&dot_git, RULES_CAP)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or_else(untrusted)?;
    let named = text
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .ok_or_else(untrusted)?;
    let gitdir = root
        .join(named.trim())
        .canonicalize()
        .map_err(|_| untrusted())?;
    let inside_git = gitdir
        .parent()
        .and_then(Path::parent)
        .is_some_and(|dir| dir.file_name().is_some_and(|name| name == ".git"));
    if !inside_git || !gitdir.is_dir() {
        return Err(untrusted());
    }
    match read_regular(&gitdir.join("commondir"), 4096) {
        Ok(bytes) => {
            let common = gitdir
                .join(String::from_utf8_lossy(&bytes).trim())
                .canonicalize()
                .map_err(|_| untrusted())?;
            let real = common.file_name().is_some_and(|name| name == ".git");
            if !real || !gitdir.starts_with(&common) {
                return Err(untrusted());
            }
            Ok(common)
        }
        Err(_) => Ok(gitdir),
    }
}

/// Whether `<git>/info` exists as a real folder. A link or anything else is
/// refused; a missing one is `false`.
fn info_exists(git: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(git.join("info")) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(meta) if meta.file_type().is_symlink() => Err("info is a link".to_owned()),
        Ok(_) => Err("info is not a folder".to_owned()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether the rules in `texts` already ignore (or share) the folder.
fn decided(root: &Path, texts: &[&Option<Vec<u8>>]) -> Option<GitignoreOutcome> {
    let mut matcher = GitignoreBuilder::new(root);
    for text in texts.iter().copied().flatten() {
        for line in String::from_utf8_lossy(text).lines() {
            let _ = matcher.add_line(None, line);
        }
    }
    // The folder itself is what is asked about, so `*.json` does not count.
    // `.lzr/*` and `.lzr/memory/notes/` leave the folder itself unmatched but
    // ignore everything in it, so the notes folder is asked about too.
    let matcher = matcher.build().ok()?;
    for dir in [STORE_DIR.to_owned(), format!("{STORE_DIR}/{NOTES_DIR}")] {
        match matcher.matched_path_or_any_parents(&dir, true) {
            Match::Ignore(_) => return Some(GitignoreOutcome::AlreadyIgnored),
            Match::Whitelist(_) => return Some(GitignoreOutcome::Shared),
            Match::None => {}
        }
    }
    None
}

/// The entry line, ended like the file it joins and after a line break when
/// that file does not end in one.
fn entry_for(current: &Option<Vec<u8>>) -> String {
    let eol = match current {
        Some(bytes) if bytes.windows(2).any(|w| w == b"\r\n") => "\r\n",
        _ => "\n",
    };
    let unterminated = current
        .as_ref()
        .is_some_and(|b| !b.is_empty() && !b.ends_with(b"\n"));
    format!("{}{STORE_DIR}/{eol}", if unterminated { eol } else { "" })
}

/// Decides and applies the edit for the repository at `root`. Call it before
/// `.lzr/` exists, so there is never an untracked `.lzr/` window. The tracked
/// `.gitignore` is only read, and a rules file that cannot be read adds no
/// rule.
pub fn ensure(root: &Path) -> GitignoreOutcome {
    edit(root).unwrap_or_else(GitignoreOutcome::ExcludeFailed)
}

fn edit(root: &Path) -> Result<GitignoreOutcome, String> {
    let git = git_dir(root)?;
    let info = info_exists(&git)?;
    let file = git.join("info/exclude");
    let current = if info { read_rules(&file)? } else { None };
    let tracked = read_rules(&root.join(".gitignore")).ok().flatten();
    if let Some(outcome) = decided(root, &[&current, &tracked]) {
        return Ok(outcome);
    }
    if !info {
        fs::create_dir(git.join("info")).map_err(|e| e.to_string())?;
    }
    append(&file, &entry_for(&current))?;
    Ok(GitignoreOutcome::Excluded)
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;

    const EXCLUDED: &str =
        "added .lzr/ to .git/info/exclude (remove the entry to share memory through git)";

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".git/info")).unwrap();
        dir
    }

    fn untrusted() -> GitignoreOutcome {
        GitignoreOutcome::ExcludeFailed(UNTRUSTED.into())
    }

    fn exclude_file(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(dir.path().join(".git/info/exclude")).unwrap()
    }

    fn ignore_file(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(dir.path().join(".gitignore")).unwrap()
    }

    /// Writes by permission do not bind root: those tests skip there.
    fn is_root() -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn an_ignored_folder_changes_nothing() {
        for entry in [".lzr", ".lzr/", "/.lzr", ".*"] {
            let dir = repo();
            let text = format!("target/\n{entry}\n");
            fs::write(dir.path().join(".gitignore"), &text).unwrap();
            assert_eq!(
                ensure(dir.path()),
                GitignoreOutcome::AlreadyIgnored,
                "{entry}"
            );
            assert_eq!(ignore_file(&dir), text);
        }
    }

    #[test]
    fn a_rule_for_the_folders_contents_counts_as_ignoring_it() {
        for entry in [
            ".lzr/*",
            "**/.lzr",
            "**/.lzr/",
            ".lzr/**",
            ".lzr/memory/notes/",
        ] {
            let dir = repo();
            let text = format!("target/\n{entry}\n");
            fs::write(dir.path().join(".gitignore"), &text).unwrap();
            assert_eq!(
                ensure(dir.path()),
                GitignoreOutcome::AlreadyIgnored,
                "{entry}"
            );
            assert_eq!(ignore_file(&dir), text, "{entry}");
        }
    }

    /// A checkout `sub` whose `.git` file names `gitdir`, inside `dir`.
    fn checkout(dir: &tempfile::TempDir, gitdir: &Path) -> PathBuf {
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        sub
    }

    #[test]
    fn a_git_file_points_to_the_info_exclude_of_its_git_folder() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("super/.git/modules/x");
        fs::create_dir_all(git.join("info")).unwrap();
        fs::write(git.join("info/exclude"), ".lzr/\n").unwrap();
        let sub = checkout(&dir, &git);
        assert_eq!(ensure(&sub), GitignoreOutcome::AlreadyIgnored);
        assert!(!sub.join(".gitignore").exists());
    }

    #[test]
    fn a_git_folder_with_a_commondir_uses_the_common_info_exclude() {
        let dir = tempfile::tempdir().unwrap();
        let common = dir.path().join("main/.git");
        let gitdir = common.join("worktrees/w");
        fs::create_dir_all(common.join("info")).unwrap();
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(common.join("info/exclude"), ".lzr/\n").unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        let sub = checkout(&dir, &gitdir);
        assert_eq!(ensure(&sub), GitignoreOutcome::AlreadyIgnored);
    }

    #[test]
    fn a_git_file_that_points_outside_a_git_folder_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("info")).unwrap();
        fs::write(elsewhere.join("info/exclude"), ".lzr/\n").unwrap();
        let sub = checkout(&dir, &elsewhere);
        assert_eq!(ensure(&sub), untrusted(), "its exclude is not used");
        assert_eq!(
            fs::read_to_string(elsewhere.join("info/exclude")).unwrap(),
            ".lzr/\n"
        );
    }

    #[test]
    fn a_commondir_that_leaves_the_git_folder_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let gitdir = dir.path().join("main/.git/worktrees/w");
        let other = dir.path().join("other");
        fs::create_dir_all(&gitdir).unwrap();
        fs::create_dir_all(other.join("info")).unwrap();
        fs::write(other.join("info/exclude"), ".lzr/\n").unwrap();
        fs::write(gitdir.join("commondir"), format!("{}\n", other.display())).unwrap();
        let sub = checkout(&dir, &gitdir);
        assert_eq!(ensure(&sub), untrusted());
        assert_eq!(
            fs::read_to_string(other.join("info/exclude")).unwrap(),
            ".lzr/\n"
        );
    }

    #[test]
    fn a_whitelist_line_is_respected() {
        let dir = repo();
        fs::write(dir.path().join(".gitignore"), "*\n!.lzr\n!.lzr/**\n").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Shared);
        assert_eq!(ignore_file(&dir), "*\n!.lzr\n!.lzr/**\n");
    }

    #[test]
    fn the_git_info_exclude_file_counts() {
        let dir = repo();
        fs::write(dir.path().join(".git/info/exclude"), ".lzr/\n").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::AlreadyIgnored);
        assert!(!dir.path().join(".gitignore").exists());
    }

    #[test]
    fn a_fifo_swapped_in_after_the_check_fails_the_open_instead_of_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".gitignore");
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        // SAFETY: `path` is a valid NUL-terminated string for the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert_eq!(append(&file, ".lzr/\n"), Err("not a regular file".into()));
    }

    #[test]
    fn a_read_failure_names_its_reason_in_words() {
        assert_eq!(reason(ReadError::TooLarge), "larger than 1 MiB");
        assert_eq!(reason(ReadError::NotRegular), "not a regular file");
        assert_eq!(reason(ReadError::Unreadable), "cannot be read");
        assert_eq!(reason(ReadError::Missing), "cannot be read");
    }

    #[test]
    fn a_git_repo_gets_the_entry_in_its_local_exclude_and_no_tracked_edit() {
        let dir = repo();
        fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert_eq!(exclude_file(&dir), ".lzr/\n");
        assert_eq!(ignore_file(&dir), "target/\n");
        assert_eq!(ensure(dir.path()), GitignoreOutcome::AlreadyIgnored);
        assert_eq!(exclude_file(&dir), ".lzr/\n");
    }

    #[test]
    fn a_rule_for_json_files_does_not_count_as_ignoring_the_folder() {
        let dir = repo();
        fs::write(dir.path().join(".gitignore"), "*.json\n").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert_eq!(exclude_file(&dir), ".lzr/\n");
    }

    #[test]
    fn a_missing_trailing_newline_gets_one_before_the_entry() {
        let dir = repo();
        fs::write(dir.path().join(".git/info/exclude"), "x").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert_eq!(exclude_file(&dir), "x\n.lzr/\n");
    }

    #[test]
    fn a_fifo_exclude_is_refused_without_blocking() {
        let dir = repo();
        let path =
            std::ffi::CString::new(dir.path().join(".git/info/exclude").to_str().unwrap()).unwrap();
        // SAFETY: `path` is a valid NUL-terminated string for the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert_eq!(
            ensure(dir.path()),
            GitignoreOutcome::ExcludeFailed("not a regular file".into())
        );
    }

    #[test]
    fn a_huge_exclude_is_refused_instead_of_read_whole() {
        let dir = repo();
        fs::write(
            dir.path().join(".git/info/exclude"),
            vec![b'#'; 2 * 1024 * 1024],
        )
        .unwrap();
        assert_eq!(
            ensure(dir.path()),
            GitignoreOutcome::ExcludeFailed("larger than 1 MiB".into())
        );
    }

    #[test]
    fn a_folder_that_is_not_a_repo_is_refused_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            ensure(dir.path()),
            GitignoreOutcome::ExcludeFailed("this is not a git repository".into())
        );
        assert!(!dir.path().join(".gitignore").exists());
    }

    #[test]
    fn a_separate_git_folder_and_a_nested_submodule_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let separate = dir.path().join("elsewhere");
        fs::create_dir_all(separate.join("info")).unwrap();
        fs::write(separate.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let sub = checkout(&dir, &separate);
        assert_eq!(ensure(&sub), untrusted());
        let nested = dir.path().join("super/.git/modules/a/modules/b");
        fs::create_dir_all(nested.join("info")).unwrap();
        let sub2 = dir.path().join("sub2");
        fs::create_dir_all(&sub2).unwrap();
        fs::write(sub2.join(".git"), format!("gitdir: {}\n", nested.display())).unwrap();
        assert_eq!(ensure(&sub2), untrusted());
        assert!(!separate.join("info/exclude").exists());
        assert!(!nested.join("info/exclude").exists());
    }

    #[test]
    fn a_git_repo_without_a_gitignore_still_gets_none() {
        let dir = repo();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert!(!dir.path().join(".gitignore").exists());
    }

    #[test]
    fn a_repo_that_lists_the_folder_in_its_gitignore_is_left_alone() {
        let dir = repo();
        fs::write(dir.path().join(".gitignore"), ".lzr/\n").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::AlreadyIgnored);
        assert_eq!(ignore_file(&dir), ".lzr/\n");
        assert_eq!(exclude_file_or_none(&dir), None);
    }

    fn exclude_file_or_none(dir: &tempfile::TempDir) -> Option<String> {
        fs::read_to_string(dir.path().join(".git/info/exclude")).ok()
    }

    #[test]
    fn the_exclude_entry_is_appended_with_its_line_ending() {
        let dir = repo();
        fs::write(dir.path().join(".git/info/exclude"), "# c\r\nx").unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert_eq!(exclude_file(&dir), "# c\r\nx\r\n.lzr/\r\n");
    }

    #[test]
    fn a_missing_info_folder_is_made() {
        let dir = repo();
        fs::remove_dir(dir.path().join(".git/info")).unwrap();
        assert_eq!(ensure(dir.path()), GitignoreOutcome::Excluded);
        assert_eq!(exclude_file(&dir), ".lzr/\n");
    }

    #[test]
    fn a_worktree_writes_the_common_exclude() {
        let dir = tempfile::tempdir().unwrap();
        let common = dir.path().join("main/.git");
        let gitdir = common.join("worktrees/w");
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        let sub = checkout(&dir, &gitdir);
        assert_eq!(ensure(&sub), GitignoreOutcome::Excluded);
        assert_eq!(
            fs::read_to_string(common.join("info/exclude")).unwrap(),
            ".lzr/\n"
        );
    }

    #[test]
    fn an_unwritable_exclude_reports_the_failure() {
        if is_root() {
            return;
        }
        let dir = repo();
        let file = dir.path().join(".git/info/exclude");
        fs::write(&file, "x\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        let outcome = ensure(dir.path());
        assert!(
            matches!(outcome, GitignoreOutcome::ExcludeFailed(_)),
            "{outcome:?}"
        );
        let line = outcome.line().unwrap();
        assert!(
            line.starts_with("could not update .git/info/exclude: "),
            "{line}"
        );
        assert!(line.contains("; .lzr/ may show as untracked"), "{line}");
        assert_eq!(exclude_file(&dir), "x\n");
    }

    #[test]
    fn a_symlinked_dot_git_is_refused_and_its_target_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir_all(real.join("info")).unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&real, root.join(".git")).unwrap();
        let outcome = ensure(&root);
        assert!(
            matches!(outcome, GitignoreOutcome::ExcludeFailed(_)),
            "{outcome:?}"
        );
        assert!(!real.join("info/exclude").exists());
    }

    #[test]
    fn a_symlinked_info_folder_is_refused_and_its_target_untouched() {
        let dir = repo();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::remove_dir(dir.path().join(".git/info")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.path().join(".git/info")).unwrap();
        let outcome = ensure(dir.path());
        assert!(
            matches!(outcome, GitignoreOutcome::ExcludeFailed(_)),
            "{outcome:?}"
        );
        assert!(!elsewhere.join("exclude").exists());
    }

    #[test]
    fn a_dangling_info_link_is_refused_and_not_created_through() {
        let dir = repo();
        fs::remove_dir(dir.path().join(".git/info")).unwrap();
        let nowhere = dir.path().join("nowhere");
        std::os::unix::fs::symlink(&nowhere, dir.path().join(".git/info")).unwrap();
        assert!(matches!(
            ensure(dir.path()),
            GitignoreOutcome::ExcludeFailed(_)
        ));
        assert!(!nowhere.exists());
    }

    #[test]
    fn a_symlinked_exclude_is_refused_and_its_target_untouched() {
        let dir = repo();
        let target = dir.path().join("elsewhere");
        fs::write(&target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(".git/info/exclude")).unwrap();
        let outcome = ensure(dir.path());
        assert!(
            matches!(outcome, GitignoreOutcome::ExcludeFailed(_)),
            "{outcome:?}"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");
    }

    #[test]
    fn a_refusal_says_what_the_user_can_do() {
        let line = untrusted().line().unwrap();
        assert!(
            line.ends_with("add .lzr/ to .gitignore or .git/info/exclude yourself"),
            "{line}"
        );
        assert!(
            line.starts_with("could not update .git/info/exclude: "),
            "{line}"
        );
    }

    // Spec (project-memory-store, Gitignore handling): the lines.
    #[test]
    fn only_a_real_edit_or_a_failure_has_a_line() {
        let line = |o: GitignoreOutcome| o.line();
        assert_eq!(line(GitignoreOutcome::AlreadyIgnored), None);
        assert_eq!(line(GitignoreOutcome::Shared), None);
        assert_eq!(line(GitignoreOutcome::Excluded).as_deref(), Some(EXCLUDED));
        assert_eq!(
            line(GitignoreOutcome::ExcludeFailed("disk full".into())).as_deref(),
            Some(
                "could not update .git/info/exclude: disk full; .lzr/ may show as untracked; add .lzr/ to .gitignore or .git/info/exclude yourself"
            )
        );
    }
}

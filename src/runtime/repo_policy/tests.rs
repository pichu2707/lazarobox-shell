use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use super::*;

const LOCAL: &str = "[ai]\nlocal_only = true\n";

fn policy(dir: &Path, text: &str) -> PathBuf {
    fs::create_dir_all(dir.join(".lzr")).unwrap();
    let file = dir.join(".lzr/policy.toml");
    fs::write(&file, text).unwrap();
    file
}

fn repo(dir: &Path) {
    fs::create_dir_all(dir.join(".git")).unwrap();
}

fn found(dir: &Path) -> Option<(PathBuf, Option<String>)> {
    find(dir).map(|p| (p.path().to_path_buf(), p.problem().map(str::to_owned)))
}

// Spec: File in the repository root.
#[test]
fn a_file_at_the_git_root_is_found_from_a_subfolder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("acme");
    repo(&root);
    let file = policy(&root, LOCAL);
    fs::create_dir_all(root.join("src/deep")).unwrap();
    assert_eq!(found(&root.join("src/deep")), Some((file.clone(), None)));
    assert_eq!(found(&root), Some((file, None)));
}

// Spec: Not above the git root.
#[test]
fn the_search_stops_after_the_git_root() {
    let tmp = tempfile::tempdir().unwrap();
    policy(tmp.path(), LOCAL);
    let root = tmp.path().join("acme");
    repo(&root);
    assert_eq!(found(&root), None);
}

// Spec: Outside git, the folder only.
#[test]
fn outside_a_repository_only_the_chat_folder_is_read() {
    let tmp = tempfile::tempdir().unwrap();
    policy(tmp.path(), LOCAL);
    let notes = tmp.path().join("notes");
    fs::create_dir_all(&notes).unwrap();
    assert_eq!(found(&notes), None);
    let file = policy(&notes, LOCAL);
    assert_eq!(found(&notes), Some((file, None)));
}

#[test]
fn the_nearest_local_file_is_named_and_false_adds_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("acme");
    repo(&root);
    let top = policy(&root, LOCAL);
    let sub = root.join("pkg");
    fs::create_dir_all(&sub).unwrap();
    policy(&sub, "[ai]\nlocal_only = false\n");
    assert_eq!(found(&sub), Some((top, None)));
    let near = policy(&sub, LOCAL);
    assert_eq!(found(&sub), Some((near, None)));
}

#[test]
fn a_missing_or_false_file_is_no_rule() {
    let tmp = tempfile::tempdir().unwrap();
    repo(tmp.path());
    assert_eq!(found(tmp.path()), None);
    policy(tmp.path(), "[ai]\nlocal_only = false\n");
    assert_eq!(found(tmp.path()), None);
}

// Spec: Unknown key fails closed.
#[test]
fn a_bad_file_fails_closed_and_names_the_problem() {
    let tmp = tempfile::tempdir().unwrap();
    repo(tmp.path());
    let file = policy(tmp.path(), "[ai]\nengines = [\"ollama\"]\n");
    assert_eq!(
        found(tmp.path()),
        Some((file.clone(), Some("unknown key: ai.engines".to_owned())))
    );
    fs::write(&file, [0xff, 0xfe]).unwrap();
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("not valid TOML")
    );
    fs::write(&file, "#".repeat(4097)).unwrap();
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("larger than 4 KiB")
    );
    fs::write(&file, format!("{LOCAL}{}", "#".repeat(4000))).unwrap();
    assert_eq!(found(tmp.path()).unwrap().1, None);
}

// Spec: Symlink and FIFO.
#[test]
fn a_symlinked_file_or_folder_is_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real");
    fs::create_dir_all(&real).unwrap();
    let valid = policy(&real, LOCAL);
    let one = tmp.path().join("one");
    repo(&one);
    fs::create_dir_all(one.join(".lzr")).unwrap();
    symlink(&valid, one.join(".lzr/policy.toml")).unwrap();
    assert_eq!(
        found(&one),
        Some((
            one.join(".lzr/policy.toml"),
            Some("not a regular file".to_owned())
        ))
    );
    let two = tmp.path().join("two");
    repo(&two);
    symlink(real.join(".lzr"), two.join(".lzr")).unwrap();
    assert_eq!(
        found(&two),
        Some((
            two.join(".lzr/policy.toml"),
            Some("not a regular file".to_owned())
        ))
    );
}

#[test]
fn a_fifo_and_a_directory_do_not_block_and_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    repo(tmp.path());
    fs::create_dir_all(tmp.path().join(".lzr")).unwrap();
    let file = tmp.path().join(".lzr/policy.toml");
    let c = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("not a regular file")
    );
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("not a regular file")
    );
}

// Review S1: a bare file named `.lzr` holds no policy.
#[test]
fn a_regular_file_named_lzr_is_no_rule() {
    let tmp = tempfile::tempdir().unwrap();
    repo(tmp.path());
    fs::write(tmp.path().join(".lzr"), LOCAL).unwrap();
    assert_eq!(found(tmp.path()), None);
}

/// Puts the permissions back when the test ends, even when it fails.
struct Restore(PathBuf, u32);

impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1));
    }
}

// Review S1: permission denied on the file or on `.lzr` is `cannot be read`.
#[test]
fn a_file_or_folder_that_cannot_be_read_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads anything: nothing to deny
    }
    let tmp = tempfile::tempdir().unwrap();
    repo(tmp.path());
    let file = policy(tmp.path(), LOCAL);
    let _file = Restore(file.clone(), 0o644);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("cannot be read")
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let dir = tmp.path().join(".lzr");
    let _dir = Restore(dir.clone(), 0o755);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        found(tmp.path()).unwrap().1.as_deref(),
        Some("cannot be read")
    );
}

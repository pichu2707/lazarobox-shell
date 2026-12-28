use std::os::unix::fs::PermissionsExt;

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;

#[test]
fn a_scratch_folder_is_private_canonical_and_gone_when_dropped() {
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let scratch = Scratch::unique(&parent.join("tmp"), "run").unwrap();
    let path = scratch.path().to_path_buf();
    assert!(path.starts_with(parent.join("tmp")));
    assert_eq!(path, path.canonicalize().unwrap());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // A run leaves files behind, some of them read-only folders' worth.
    std::fs::create_dir_all(path.join("a/b")).unwrap();
    std::fs::write(path.join("a/b/f"), "x").unwrap();
    drop(scratch);
    assert!(!path.exists());
    assert!(parent.join("tmp").exists(), "only its own folder goes");
}

#[test]
fn two_scratch_folders_never_share_a_name() {
    let parent = tempfile::tempdir().unwrap();
    let one = Scratch::unique(parent.path(), "run").unwrap();
    let two = Scratch::unique(parent.path(), "run").unwrap();
    assert_ne!(one.path(), two.path());
}

#[test]
fn a_folder_that_exists_is_refused_and_left_alone() {
    let parent = tempfile::tempdir().unwrap();
    let taken = parent.path().join("taken");
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("keep"), "x").unwrap();
    assert!(Scratch::exact(&taken).is_err());
    assert!(taken.join("keep").exists());
}

#[test]
fn a_link_put_in_its_place_is_removed_without_following_it() {
    let parent = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("keep"), "x").unwrap();
    let scratch = Scratch::exact(&parent.path().join("go")).unwrap();
    let path = scratch.path().to_path_buf();
    // The program swapped its folder for a link to somewhere else.
    std::fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(outside.path(), &path).unwrap();
    drop(scratch);
    assert!(std::fs::symlink_metadata(&path).is_err());
    assert!(outside.path().join("keep").exists());
}

#[test]
fn a_name_taken_in_advance_is_skipped_not_a_hard_error() {
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    // What a program in the project could plant: the names a run would pick.
    std::fs::create_dir(parent.join("go-1")).unwrap();
    std::fs::write(parent.join("go-2"), "a file").unwrap();
    std::os::unix::fs::symlink("/nonexistent", parent.join("go-3")).unwrap();
    let mut tried = Vec::new();
    let scratch = Scratch::unique_with(&parent, |attempt| {
        tried.push(attempt);
        format!("go-{}", attempt + 1)
    })
    .unwrap();
    assert_eq!(scratch.path(), parent.join("go-4"));
    assert_eq!(tried, [0, 1, 2, 3]);
}

#[test]
fn every_name_taken_gives_up_after_a_bounded_number_of_tries() {
    let parent = tempfile::tempdir().unwrap();
    std::fs::create_dir(parent.path().join("same")).unwrap();
    let mut tries = 0;
    let err = Scratch::unique_with(parent.path(), |_| {
        tries += 1;
        "same".to_owned()
    })
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert!((1..=64).contains(&tries), "{tries}");
}

#[test]
fn the_names_of_two_runs_differ_in_more_than_a_counter() {
    let parent = tempfile::tempdir().unwrap();
    let one = Scratch::unique(parent.path(), "run").unwrap();
    let name = one
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    // prefix, pid, counter and a time part: the first name is not guessable.
    assert!(
        name.starts_with("run-") && name.matches('-').count() >= 3,
        "{name}"
    );
}

#[test]
fn a_read_only_subfolder_left_by_the_program_does_not_stop_the_removal() {
    let parent = tempfile::tempdir().unwrap();
    let scratch = Scratch::unique(parent.path(), "run").unwrap();
    let path = scratch.path().to_path_buf();
    // `go` and `cargo` leave these: a module cache is made read-only.
    std::fs::create_dir_all(path.join("mod/deep")).unwrap();
    std::fs::write(path.join("mod/deep/f"), "x").unwrap();
    std::fs::set_permissions(
        path.join("mod/deep"),
        std::fs::Permissions::from_mode(0o500),
    )
    .unwrap();
    std::fs::set_permissions(path.join("mod"), std::fs::Permissions::from_mode(0o500)).unwrap();
    assert_eq!(scratch.finish(), Vec::<PathBuf>::new());
    assert!(!path.exists());
}

#[test]
fn the_chmod_never_follows_a_link_out_of_the_folder() {
    let parent = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::set_permissions(outside.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let scratch = Scratch::unique(parent.path(), "run").unwrap();
    let path = scratch.path().to_path_buf();
    std::fs::create_dir(path.join("locked")).unwrap();
    std::fs::write(path.join("locked/f"), "x").unwrap();
    std::fs::set_permissions(path.join("locked"), std::fs::Permissions::from_mode(0o500)).unwrap();
    std::os::unix::fs::symlink(outside.path(), path.join("link")).unwrap();
    assert!(scratch.finish().is_empty());
    let mode = std::fs::metadata(outside.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o500, "a link's target is never touched");
    std::fs::set_permissions(outside.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn what_cannot_be_removed_is_reported_not_swallowed() {
    let parent = tempfile::tempdir().unwrap();
    let fence = parent.path().join("fence");
    std::fs::create_dir(&fence).unwrap();
    let scratch = Scratch::unique(&fence, "run").unwrap();
    let path = scratch.path().to_path_buf();
    // Nothing can be unlinked from a folder that is not writable.
    std::fs::set_permissions(&fence, std::fs::Permissions::from_mode(0o500)).unwrap();
    let left = scratch.finish();
    std::fs::set_permissions(&fence, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(left, std::slice::from_ref(&path));
    assert!(path.exists());
}

/// How deep the deep trees go: as deep as a path can go. `PATH_MAX` is 4096
/// on Linux (about two thousand levels) and 1024 on macOS, where a tree of
/// 1500 levels cannot even be made (`ENAMETOOLONG`); 400 levels is 800 bytes
/// of name plus the temp folder.
const DEEP: usize = if cfg!(target_os = "macos") { 400 } else { 1500 };

/// A chain of `levels` one-letter folders under `base`.
fn deep(base: &Path, levels: usize) -> PathBuf {
    let mut path = base.to_path_buf();
    for _ in 0..levels {
        path.push("d");
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn a_deep_read_only_tree_is_removed_by_a_scratch_finish() {
    let parent = tempfile::tempdir().unwrap();
    let scratch = Scratch::unique(parent.path(), "run").unwrap();
    let path = scratch.path().to_path_buf();
    let bottom = deep(&path, DEEP);
    std::fs::set_permissions(&bottom, std::fs::Permissions::from_mode(0o500)).unwrap();
    std::fs::set_permissions(path.join("d"), std::fs::Permissions::from_mode(0o500)).unwrap();
    assert_eq!(scratch.finish(), Vec::<PathBuf>::new());
    assert!(!path.exists());
}

/// A chain of `levels` folders named `d` at `top`, built from the bottom with
/// short paths only: no path can name its deepest folder.
pub(crate) fn chain(top: &Path, levels: usize) {
    let next = top.with_file_name("chain-next");
    for _ in 0..levels {
        std::fs::create_dir(&next).unwrap();
        std::fs::rename(top, next.join("d")).unwrap();
        std::fs::rename(&next, top).unwrap();
    }
}

const CHILD: &str = "LAZAROBOX_TEST_DEEP_REMOVAL";

// A program decides how deep a tree is: removing one must need neither a
// frame nor an open folder per level. In a process of its own, so that the
// low open-files limit is nobody else's and a crash fails only this test.
#[test]
fn a_tree_deeper_than_any_stack_goes_with_few_open_files() {
    use std::os::unix::process::CommandExt;

    if std::env::var_os(CHILD).is_none() {
        let name =
            "runtime::tools::scratch::tests::a_tree_deeper_than_any_stack_goes_with_few_open_files";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args([name, "--exact", "--nocapture"]).env(CHILD, "1");
        // SAFETY: `setrlimit` is async-signal-safe.
        unsafe {
            child.pre_exec(|| {
                let few = libc::rlimit {
                    rlim_cur: 20,
                    rlim_max: 20,
                };
                match libc::setrlimit(libc::RLIMIT_NOFILE, &few) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                }
            });
        }
        let out = child.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("kept"), "x").unwrap();
    let scratch = Scratch::unique(parent.path(), "run").unwrap();
    let path = scratch.path().to_path_buf();
    let top = path.join("d");
    std::fs::create_dir(&top).unwrap();
    // At the bottom: links out, a file and folders with no permissions.
    std::os::unix::fs::symlink(outside.path(), top.join("out-folder")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("kept"), top.join("out-file")).unwrap();
    std::fs::create_dir_all(top.join("shut/inner")).unwrap();
    std::fs::write(top.join("shut/inner/f"), "x").unwrap();
    let mode = |bits| std::fs::Permissions::from_mode(bits);
    std::fs::set_permissions(top.join("shut/inner"), mode(0)).unwrap();
    std::fs::set_permissions(top.join("shut"), mode(0)).unwrap();
    chain(&top, 60_000);
    std::os::unix::fs::symlink(outside.path(), path.join("link")).unwrap();
    let left = std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || scratch.finish())
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(left, Vec::<PathBuf>::new());
    assert!(!path.exists());
    assert!(outside.path().join("kept").is_file());
}

#[test]
fn a_missing_folder_is_made_for_the_run_and_taken_away_after_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let lzr = dir.path().join(".lzr");
    let first = Reserved::new(&lzr).unwrap();
    let second = Reserved::new(&lzr).unwrap();
    assert!(lzr.is_dir());
    drop(first);
    assert!(lzr.is_dir(), "another run still has it locked");
    drop(second);
    assert!(!lzr.exists());
}

#[test]
fn a_folder_that_was_there_or_got_content_stays() {
    let dir = tempfile::tempdir().unwrap();
    let lzr = dir.path().join(".lzr");
    fs::create_dir(&lzr).unwrap();
    drop(Reserved::new(&lzr).unwrap());
    assert!(lzr.is_dir());
    fs::remove_dir(&lzr).unwrap();
    let held = Reserved::new(&lzr).unwrap();
    fs::write(lzr.join("note"), "x").unwrap();
    drop(held);
    assert!(lzr.join("note").is_file());
}

// Nothing is emptied across a mount point or another file system: only asked
// here, with `/proc` of the system, and nothing is touched.
#[cfg(target_os = "linux")]
#[test]
fn a_mounted_folder_is_told_from_one_of_the_tree() {
    let root = std::fs::File::open("/").unwrap();
    assert!(elsewhere(&root, c"proc"));
    let parent = tempfile::tempdir().unwrap();
    std::fs::create_dir(parent.path().join("own")).unwrap();
    std::fs::write(parent.path().join("file"), "x").unwrap();
    let parent = std::fs::File::open(parent.path()).unwrap();
    assert!(!elsewhere(&parent, c"own"));
    assert!(!elsewhere(&parent, c"file"));
}

/// The other lazarobox of [`another_process_s_reservation_is_not_removed`]:
/// it holds the folder until the file `go` is there.
#[test]
#[ignore = "run by another test, in a process of its own"]
fn hold_a_reserved_folder() {
    let Ok(path) = std::env::var("LAZAROBOX_TEST_RESERVE") else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let _held = Reserved::new(&path).unwrap();
    let beside = path.parent().unwrap();
    fs::write(beside.join("held"), "").unwrap();
    for _ in 0..500 {
        if beside.join("go").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Starts [`hold_a_reserved_folder`] on `path` and waits until it holds it.
fn another_holds(path: &Path) -> std::process::Child {
    let beside = path.parent().unwrap();
    let mut other = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime::tools::scratch::tests::hold_a_reserved_folder",
            "--ignored",
        ])
        .env("LAZAROBOX_TEST_RESERVE", path)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if beside.join("held").exists() {
            return other;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    other.kill().unwrap();
    other.wait().unwrap();
    panic!("the other process holds nothing");
}

// A folder another lazarobox reserved is under a running command's lock:
// removing it would take that lock away.
#[test]
fn another_process_s_reservation_is_not_removed() {
    for name in [".git", ".lzr"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let go = |other: &mut std::process::Child| {
            fs::write(dir.path().join("go"), "").unwrap();
            assert!(other.wait().unwrap().success());
            fs::remove_file(dir.path().join("go")).unwrap();
            fs::remove_file(dir.path().join("held")).unwrap();
        };
        // This one ends first.
        let mut other = another_holds(&path);
        let mine = Reserved::new(&path).unwrap();
        assert!(mine.ours(), "{name}");
        drop(mine);
        assert!(path.is_dir(), "{name} was removed under the other");
        go(&mut other);
        assert!(!path.exists(), "{name} stayed after both");
        // The other ends first.
        let mut other = another_holds(&path);
        let mine = Reserved::new(&path).unwrap();
        go(&mut other);
        assert!(path.is_dir(), "{name} was removed under this one");
        drop(mine);
        assert!(!path.exists(), "{name} stayed after both");
    }
}

// What a killed process left is held by nobody.
#[test]
fn a_git_folder_a_killed_process_left_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join(".git");
    let mut other = another_holds(&git);
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(git.is_dir());
    drop(Reserved::new(&git).unwrap());
    assert!(!git.exists());
}

// A file system that cannot lock must not leave the folder writable: it is
// still reserved, and only its removal is given up.
#[test]
fn a_folder_that_cannot_be_held_stays_reserved_and_is_not_removed() {
    for name in [".git", ".lzr"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let held = Reserved::reserve(&path, patience_ends(), &|_, _| false).unwrap();
        assert!(held.ours() && path.is_dir(), "{name}");
        drop(held);
        assert!(path.is_dir(), "{name}");
    }
}

// A command may hold a lock on a folder another lazarobox reserves, or on the
// project: nothing waits for it without an end.
#[test]
fn a_lock_someone_keeps_is_not_waited_for_past_the_limit() {
    for which in ["folder", "project"] {
        let dir = tempfile::tempdir().unwrap();
        let lzr = dir.path().join(".lzr");
        fs::create_dir(&lzr).unwrap();
        let locked = if which == "folder" { &lzr } else { dir.path() };
        let other = fs::File::open(locked).unwrap();
        assert!(flock(&other, libc::LOCK_EX | libc::LOCK_NB));
        let (tx, rx) = std::sync::mpsc::channel();
        let path = lzr.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let held = Reserved::new(&path).unwrap();
            let waited = held.waited_out();
            drop(held);
            tx.send((waited, started.elapsed())).unwrap();
        });
        let (waited, took) = rx.recv_timeout(Duration::from_secs(8)).expect(which);
        assert!(waited, "{which}");
        assert!(took < Duration::from_secs(5), "{which}: {took:?}");
        assert!(lzr.is_dir(), "{which}");
    }
}

#[test]
fn a_folder_made_here_goes_once_the_project_is_free_again() {
    let dir = tempfile::tempdir().unwrap();
    let lzr = dir.path().join(".lzr");
    let held = Reserved::new(&lzr).unwrap();
    let other = fs::File::open(dir.path()).unwrap();
    assert!(flock(&other, libc::LOCK_EX | libc::LOCK_NB));
    let started = Instant::now();
    drop(held);
    // The drop does not wait where it is called.
    assert!(started.elapsed() < Duration::from_millis(500));
    drop(other);
    for _ in 0..300 {
        if !lzr.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the folder stayed");
}

// Every lock of one run is waited for against the same clock.
#[test]
fn the_locks_of_a_run_are_waited_for_two_seconds_in_all() {
    let dir = tempfile::tempdir().unwrap();
    let folders = [dir.path().join(".lzr"), dir.path().join(".git")];
    for folder in &folders {
        fs::create_dir(folder).unwrap();
    }
    let kept: Vec<fs::File> = [dir.path(), &folders[0], &folders[1]]
        .iter()
        .map(|path| {
            let file = fs::File::open(path).unwrap();
            assert!(flock(&file, libc::LOCK_EX | libc::LOCK_NB));
            file
        })
        .collect();
    let started = Instant::now();
    let until = patience_ends();
    for folder in &folders {
        assert!(Reserved::new_by(folder, until).unwrap().waited_out());
    }
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    drop(kept);
}

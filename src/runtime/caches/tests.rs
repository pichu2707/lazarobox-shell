use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::UNIX_EPOCH;

use super::*;

struct Fx {
    _dir: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    cache: PathBuf,
}

fn fixture() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let at = fs::canonicalize(dir.path()).unwrap();
    let (base, root, cache) = (at.join("caches"), at.join("proj"), at.join("home/registry"));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(&cache).unwrap();
    // `home` stays beside the project, as other folders do.
    Fx {
        _dir: dir,
        base,
        root,
        cache,
    }
}

fn get(fx: &Fx) -> Private {
    prepare(&fx.base, &fx.root, std::slice::from_ref(&fx.cache)).unwrap()
}

#[test]
fn a_project_s_folder_is_private_and_keeps_what_it_downloaded() {
    let fx = fixture();
    let first = get(&fx);
    let (own, onto) = first.mounts[0].clone();
    assert_eq!(onto, fx.cache);
    assert!(own.starts_with(&fx.base));
    for folder in [&first.folder, &own] {
        let mode = fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{folder:?}");
    }
    fs::write(own.join("crate"), "x").unwrap();
    drop(first);
    assert!(get(&fx).mounts[0].0.join("crate").is_file());
    assert!(fs::read_dir(&fx.cache).unwrap().next().is_none());
}

#[test]
fn two_projects_never_share_a_folder() {
    let fx = fixture();
    let other = fx.root.with_file_name("other");
    fs::create_dir(&other).unwrap();
    let caches = std::slice::from_ref(&fx.cache);
    let a = get(&fx).mounts[0].0.clone();
    let b = prepare(&fx.base, &other, caches).unwrap().mounts[0]
        .0
        .clone();
    assert_ne!(a, b);
}

#[test]
fn another_folder_at_the_same_path_starts_fresh_unless_one_is_in_use() {
    let fx = fixture();
    let first = get(&fx);
    let own = first.mounts[0].0.clone();
    fs::write(own.join("planted"), "x").unwrap();
    // Read-only folders, as a module cache leaves them.
    fs::create_dir(own.join("ro")).unwrap();
    fs::write(own.join("ro/file"), "x").unwrap();
    fs::set_permissions(own.join("ro"), fs::Permissions::from_mode(0o500)).unwrap();
    // Kept aside, so the new folder cannot get its inode.
    fs::rename(&fx.root, fx.root.with_file_name("old")).unwrap();
    fs::create_dir(&fx.root).unwrap();
    assert!(prepare(&fx.base, &fx.root, std::slice::from_ref(&fx.cache)).is_err());
    assert!(own.join("planted").is_file());
    drop(first);
    let fresh = get(&fx);
    assert_eq!(fresh.mounts[0].0, own);
    assert!(fs::read_dir(&own).unwrap().next().is_none());
}

#[test]
fn a_link_where_a_folder_goes_is_refused() {
    let fx = fixture();
    let folder = get(&fx).mounts[0].0.clone();
    fs::remove_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&fx.cache, &folder).unwrap();
    assert!(prepare(&fx.base, &fx.root, std::slice::from_ref(&fx.cache)).is_err());
}

#[test]
fn the_folder_of_a_project_that_is_gone_is_swept_once_no_run_holds_it() {
    let fx = fixture();
    let held = get(&fx);
    let folder = held.folder.clone();
    fs::write(held.mounts[0].0.join("x"), "1234").unwrap();
    assert!(size(&folder) >= 4);
    sweep(&fx.base);
    assert!(folder.exists());
    fs::remove_dir(&fx.root).unwrap();
    sweep(&fx.base);
    assert!(folder.exists(), "a run still holds it");
    drop(held);
    sweep(&fx.base);
    assert!(!folder.exists());
}

// A removal that fails halfway is tried again: the stamp goes last.
#[test]
fn a_project_that_is_gone_keeps_its_stamp_until_the_rest_is_gone() {
    let fx = fixture();
    let folder = get(&fx).folder.clone();
    let stuck = folder.join("stuck");
    fs::create_dir(&stuck).unwrap();
    fs::write(stuck.join("f"), "x").unwrap();
    // The folder itself is not writable: nothing at its top can be unlinked.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    assert!(empty(&folder).is_err());
    assert!(folder.join(STAMP).is_file());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_project_is_known_by_its_inode_and_birth_not_by_its_device() {
    let fx = fixture();
    let meta = fs::metadata(&fx.root).unwrap();
    let born = meta.created().ok();
    let stamp = String::from_utf8(stamp_of(&fx.root).unwrap()).unwrap();
    let mut lines = stamp.lines();
    assert_eq!(lines.next(), Some(meta.ino().to_string().as_str()));
    let birth = born.map(|b| b.duration_since(UNIX_EPOCH).unwrap().as_nanos());
    assert_eq!(lines.next(), Some(birth.unwrap_or(0).to_string().as_str()));
    assert_eq!(root_of(stamp.as_bytes()), Some(fx.root.clone()));
}

// A drive that is not mounted: the folder above the project is empty or gone.
#[test]
fn a_project_whose_parent_is_missing_or_empty_is_not_swept() {
    let fx = fixture();
    let drive = fx.root.with_file_name("drive");
    let project = drive.join("proj");
    fs::create_dir_all(&project).unwrap();
    let folder = prepare(&fx.base, &project, std::slice::from_ref(&fx.cache))
        .unwrap()
        .folder
        .clone();
    fs::remove_dir(&project).unwrap();
    sweep(&fx.base);
    assert!(folder.exists(), "an empty mount point");
    fs::remove_dir(&drive).unwrap();
    sweep(&fx.base);
    assert!(folder.exists(), "no mount point");
    fs::create_dir_all(drive.join("other")).unwrap();
    sweep(&fx.base);
    assert!(!folder.exists());
}

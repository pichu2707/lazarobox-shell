use super::*;

const TABLE: &[u8] = b"Num       RefCount Protocol Flags    Type St Inode Path
0000000000000000: 00000002 00000000 00010000 0001 01 1234 /run/a.sock
0000000000000000: 00000002 00000000 00010000 0001 01    7 /home/u/with space/s
0000000000000000: 00000002 00000000 00010000 0001 01 1235 @/tmp/.X11-unix/X0
0000000000000000: 00000003 00000000 00000000 0001 03 1236
0000000000000000: 00000002 00000000 00010000 0001 01 1237 relative.sock
0000000000000000: 00000002 00000000 00010000 0001 01 1234 /run/a.sock
";

#[test]
fn only_the_absolute_paths_of_the_table_are_listed_once() {
    assert_eq!(
        listed(TABLE),
        [
            PathBuf::from("/home/u/with space/s"),
            PathBuf::from("/run/a.sock")
        ]
    );
}

#[test]
fn only_granted_paths_inside_a_covered_folder_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let inside = fs::canonicalize(dir.path()).unwrap();
    let spec = JailSpec {
        rx: vec![PathBuf::from("/usr"), PathBuf::from("/tmp")],
        ro: vec![inside.clone(), inside.join("missing")],
        ..JailSpec::default()
    };
    let covered = [PathBuf::from("/tmp")];
    let back: Vec<PathBuf> = kept(&spec, &covered)
        .into_iter()
        .map(|(target, _)| target)
        .collect();
    assert_eq!(back.contains(&inside), is_under(&inside, &covered));
    for left_out in ["/usr", "/tmp"] {
        assert!(!back.contains(&PathBuf::from(left_out)), "{back:?}");
    }
    assert!(!back.contains(&inside.join("missing")));
}

#[test]
fn a_chain_of_links_is_followed_by_every_hop() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(root.join("etc")).unwrap();
    fs::write(root.join("real"), "x").unwrap();
    std::os::unix::fs::symlink("../middle", root.join("etc/first")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("middle")).unwrap();
    assert_eq!(
        links(&root.join("etc/first")),
        [
            root.join("etc/first"),
            root.join("middle"),
            root.join("real")
        ]
    );
}

#[test]
fn a_socket_gone_before_it_is_covered_is_no_failure() {
    let answer = |code| move || Err(io::Error::from_raw_os_error(code));
    assert!(gone_is_covered(answer(libc::ENOENT)).is_ok());
    assert!(gone_is_covered(answer(libc::EPERM)).is_err());
}

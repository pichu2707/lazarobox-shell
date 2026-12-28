//! What a run created, changed and deleted, and which of it can run later.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::*;

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("proj");
    fs::create_dir(&root).unwrap();
    (dir, root)
}

fn put(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn after(root: &Path, change: impl FnOnce()) -> Report {
    let before = look(root);
    change();
    compare(&before, &look(root))
}

#[test]
fn created_changed_and_deleted_files_are_listed() {
    let (_dir, root) = project();
    put(&root, "src/a.rs", "1");
    put(&root, "old", "1");
    let report = after(&root, || {
        put(&root, "src/a.rs", "22");
        put(&root, "src/new.rs", "1");
        fs::remove_file(root.join("old")).unwrap();
    });
    assert_eq!(report.created, ["src/new.rs"]);
    assert_eq!(report.changed, ["src/a.rs"]);
    assert_eq!(report.deleted, ["old"]);
    assert!(report.later.is_empty() && !report.cut, "{report:?}");
}

#[test]
fn a_run_that_changes_nothing_says_nothing() {
    let (_dir, root) = project();
    put(&root, "a", "1");
    let report = after(&root, || {});
    assert_eq!(report.lines(), Vec::<String>::new());
    assert_eq!(report.note("n"), None);
}

#[test]
fn a_rewrite_of_the_same_length_and_time_is_still_seen() {
    let (_dir, root) = project();
    put(&root, "a", "1");
    let time = fs::metadata(root.join("a")).unwrap().modified().unwrap();
    let report = after(&root, || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        put(&root, "a", "2");
        fs::File::options()
            .write(true)
            .open(root.join("a"))
            .unwrap()
            .set_modified(time)
            .unwrap();
    });
    assert_eq!(report.changed, ["a"]);
}

#[test]
fn dependencies_and_build_output_are_left_out() {
    let (_dir, root) = project();
    let report = after(&root, || {
        for name in [
            "target/a",
            ".venv/b",
            "__pycache__/c",
            ".git/index",
            "sub/target/d",
        ] {
            put(&root, name, "1");
        }
    });
    assert_eq!(report.lines(), Vec::<String>::new());
}

#[test]
fn a_change_under_node_modules_is_said_and_its_programs_named() {
    let (_dir, root) = project();
    put(&root, "node_modules/x/index.js", "1");
    let report = after(&root, || put(&root, "node_modules/x/index.js", "22"));
    assert!(
        report.lines().join("\n").contains("node_modules changed"),
        "{report:?}"
    );
    assert!(report.created.is_empty() && report.changed.is_empty());
    let report = after(&root, || put(&root, "node_modules/.bin/tool", "#!"));
    assert_eq!(report.later.len(), 1, "{report:?}");
    assert!(report.later[0].contains("node_modules/.bin/tool was created"));
}

#[test]
fn each_file_that_can_run_later_gets_its_own_line() {
    let (_dir, root) = project();
    put(&root, "Makefile", "1");
    put(&root, "vendor/lib/.git/HEAD", "1");
    let names = [
        ".envrc",
        ".vscode/tasks.json",
        ".vscode/settings.json",
        ".npmrc",
        ".husky/pre-commit",
        ".claude/settings.json",
        ".mcp.json",
        ".lzr/policy.toml",
        "package.json",
        ".github/workflows/ci.yml",
        "vendor/lib/.git/hooks/pre-commit",
        "vendor/lib/.git/config",
    ];
    let report = after(&root, || {
        for name in names {
            put(&root, name, "1");
        }
        put(&root, "Makefile", "22");
    });
    for name in names.iter().chain(&["Makefile"]) {
        let held = |line: &&String| line.starts_with(&format!("{name} was "));
        assert_eq!(
            report.later.iter().filter(held).count(),
            1,
            "{name}: {report:?}"
        );
    }
    let lines = report.lines();
    assert!(
        lines.iter().all(|line| line.starts_with(FILES_PREFIX)),
        "{lines:?}"
    );
    assert!(lines.iter().filter(|l| l.contains("can run later")).count() >= names.len());
}

#[test]
fn links_are_not_followed_and_one_that_leads_out_is_said() {
    let (dir, root) = project();
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    let report = after(&root, || {
        symlink(&out, root.join("away")).unwrap();
        put(&root, "in", "1");
        symlink("in", root.join("near")).unwrap();
        fs::write(out.join("secret-name"), "1").unwrap();
    });
    assert_eq!(report.created.len(), 3, "{report:?}");
    assert!(
        report.created[0].starts_with("away (a link out of the project)"),
        "{report:?}"
    );
    assert_eq!(report.created[2], "near");
    assert!(!report.lines().join("\n").contains("secret-name"));
}

#[test]
fn names_are_cleaned_before_they_are_drawn() {
    let (_dir, root) = project();
    let report = after(&root, || put(&root, "a\u{1b}[31m\nb\u{202e}", "1"));
    let all = report.lines().join("");
    assert!(!all.contains(['\u{1b}', '\n', '\u{202e}']), "{all:?}");
    assert!(all.contains("U+001B"), "{all:?}");
}

#[test]
fn a_long_list_is_cut_and_over_the_cap_it_says_so() {
    let (_dir, root) = project();
    let report = after(&root, || {
        for n in 0..SHOWN + 3 {
            put(&root, &format!("f{n:03}"), "1");
        }
    });
    assert!(report.lines()[0].contains("+3 more"), "{report:?}");
    let small = |root: &Path| look_up_to(root, 5);
    let before = small(&root);
    put(&root, ".envrc", "1");
    let report = compare(&before, &small(&root));
    assert!(report.cut, "{report:?}");
    assert!(
        report.created.is_empty() && report.deleted.is_empty(),
        "{report:?}"
    );
    assert!(report.lines().join("\n").contains("too many files"));
}

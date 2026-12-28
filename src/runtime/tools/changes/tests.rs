//! What a run created, changed and deleted, and which of it can run later.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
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
    assert_eq!(report.created, [r#""src/new.rs""#]);
    assert_eq!(report.changed, [r#""src/a.rs""#]);
    assert_eq!(report.deleted, [r#""old""#]);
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
    assert_eq!(report.changed, [r#""a""#]);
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
    let said = report.lines().join("\n");
    assert!(
        report.created.is_empty() && report.changed.is_empty(),
        "{report:?}"
    );
    assert!(
        said.contains("files not compared: .venv, __pycache__, target"),
        "{said}"
    );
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
    assert!(report.later[0].contains(r#""node_modules/.bin/tool" was created"#));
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
        let held = |line: &&String| line.starts_with(&format!("\"{name}\" was "));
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
        report.created[0].starts_with(r#""away" (a link out of the project)"#),
        "{report:?}"
    );
    assert_eq!(report.created[2], r#""near""#);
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
    let small = |root: &Path| look_up_to(root, 5, MODULES_CAP);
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

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn all(report: &Report) -> String {
    report.lines().join("\n")
}

#[test]
fn a_virtual_environment_s_programs_and_path_files_are_compared() {
    let (_dir, root) = project();
    put(&root, ".venv/bin/python", "1");
    put(&root, "venv/lib/python3.12/site-packages/x/mod.py", "1");
    let report = after(&root, || {
        put(&root, ".venv/bin/python", "22");
        put(&root, ".venv/bin/activate", "1");
        put(&root, "venv/lib/python3.12/site-packages/evil.pth", "1");
        put(&root, "venv/lib/python3.12/site-packages/x/mod.py", "22");
        put(&root, "target/release/app", "1");
    });
    let later = report.later.join("\n");
    for name in [
        ".venv/bin/python",
        ".venv/bin/activate",
        "venv/lib/python3.12/site-packages/evil.pth",
    ] {
        assert!(
            later.contains(&format!("\"{name}\" was ")),
            "{name}: {later}"
        );
    }
    assert!(!all(&report).contains("mod.py"), "{report:?}");
    assert!(
        all(&report).contains("files not compared: .venv, target, venv"),
        "{report:?}"
    );
}

#[test]
fn a_folder_that_cannot_be_looked_into_is_said() {
    let (_dir, root) = project();
    put(&root, ".husky/pre-commit", "1");
    put(&root, "half/a", "1");
    let report = after(&root, || {
        put(&root, "x/Makefile", "evil");
        mode(&root.join("x"), 0o000);
        mode(&root.join(".husky"), 0o111);
        mode(&root.join("half"), 0o600);
    });
    for name in ["x", ".husky", "half"] {
        mode(&root.join(name), 0o755);
        let said = format!("could not look inside \"{name}\"");
        assert!(all(&report).contains(&said), "{name}: {report:?}");
    }
    assert!(report.deleted.is_empty(), "{report:?}");
}

#[test]
fn new_empty_folders_and_changed_modes_are_said() {
    let (_dir, root) = project();
    put(&root, "d/a", "1");
    put(&root, "run", "1");
    let report = after(&root, || {
        fs::create_dir(root.join("empty")).unwrap();
        put(&root, "full/a", "1");
        mode(&root.join("d"), 0o700);
        mode(&root.join("run"), 0o755);
    });
    assert!(
        report
            .created
            .contains(&r#""empty/" (empty folder)"#.to_owned()),
        "{report:?}"
    );
    assert!(!all(&report).contains(r#""full/""#), "{report:?}");
    assert!(
        report
            .changed
            .contains(&r#""d/" (mode now 700)"#.to_owned()),
        "{report:?}"
    );
    assert!(
        report
            .changed
            .contains(&r#""run" (mode now 755)"#.to_owned()),
        "{report:?}"
    );
    assert!(
        report
            .later
            .iter()
            .any(|line| line.starts_with(r#""run" was made executable"#)),
        "{report:?}"
    );
}

#[test]
fn a_new_program_is_said_to_run_later() {
    let (_dir, root) = project();
    let report = after(&root, || {
        put(&root, "tool", "1");
        mode(&root.join("tool"), 0o755);
    });
    assert!(
        report
            .later
            .iter()
            .any(|line| line.starts_with(r#""tool" was made executable"#)),
        "{report:?}"
    );
}

#[test]
fn over_a_cap_only_the_side_that_was_cut_is_not_trusted() {
    let (_dir, root) = project();
    let small = |root: &Path| look_up_to(root, 2, MODULES_CAP);
    put(&root, "a", "1");
    put(&root, "b", "1");
    // Only the look after is cut: what it holds anew is new.
    let before = small(&root);
    put(&root, "0new", "1");
    let report = compare(&before, &small(&root));
    assert!(report.cut && report.deleted.is_empty(), "{report:?}");
    assert_eq!(report.created, [r#""0new""#]);
    // Only the look before is cut: what is gone was there.
    let before = small(&root);
    fs::remove_file(root.join("0new")).unwrap();
    fs::remove_file(root.join("b")).unwrap();
    let report = compare(&before, &small(&root));
    assert!(report.cut && report.created.is_empty(), "{report:?}");
    assert!(
        report.deleted.contains(&r#""0new""#.to_owned()),
        "{report:?}"
    );
}

#[test]
fn node_modules_over_its_cap_on_either_side_is_said() {
    let (_dir, root) = project();
    let small = |root: &Path| look_up_to(root, CAP, 2);
    let before = small(&root);
    for name in ["a", "b", "c"] {
        put(&root, &format!("node_modules/{name}"), "1");
    }
    let report = compare(&before, &small(&root));
    assert!(
        all(&report).contains("node_modules is too large"),
        "{report:?}"
    );
    let report = compare(&small(&root), &look_up_to(&root, CAP, MODULES_CAP));
    assert!(
        all(&report).contains("node_modules is too large"),
        "{report:?}"
    );
}

#[test]
fn files_that_can_run_later_past_the_lines_shown_are_counted() {
    let (_dir, root) = project();
    let report = after(&root, || {
        for n in 0..SHOWN + 2 {
            put(&root, &format!("s{n:03}.sh"), "1");
        }
    });
    assert!(
        all(&report).contains("2 more files that can run later changed"),
        "{report:?}"
    );
}

#[test]
fn files_that_editors_agents_and_tools_start_from_run_later() {
    for name in [
        "AGENTS.md",
        "sub/CLAUDE.md",
        "GEMINI.md",
        ".cursorrules",
        ".cursor/rules/a",
        ".codex/config.toml",
        ".gemini/settings.json",
        ".opencode/a",
        "opencode.json",
        ".idea/a.xml",
        "x.code-workspace",
        ".zed/tasks.json",
        ".nvim.lua",
        ".lazy.lua",
        ".dir-locals.el",
        "Taskfile.yml",
        "gradlew",
        "mvnw",
        "configure",
        "meson.build",
        "flake.nix",
        "shell.nix",
        "composer.json",
        "Gemfile",
        "app/app.csproj",
        "Directory.Build.props",
        "lefthook.yml",
        "Procfile",
        "sitecustomize.py",
        "a.pth",
        ".gdbinit",
        ".github/actions/a/action.yml",
        ".circleci/config.yml",
        "Jenkinsfile",
        "azure-pipelines.yml",
        "infra/main.tf",
    ] {
        assert!(runs_later(Path::new(name)), "{name}");
    }
    for name in ["src/a.rs", "docs/agents.txt", ".github/ISSUE_TEMPLATE/a.md"] {
        assert!(!runs_later(Path::new(name)), "{name}");
    }
}

#[test]
fn a_name_cannot_read_as_several_or_as_a_count() {
    let (_dir, root) = project();
    let report = after(&root, || put(&root, "a, \"b\" +3 more", "1"));
    assert_eq!(report.created, [r#""a, \"b\" +3 more""#]);
}

// `..` after a link goes up from where the link leads, not from its name.
#[test]
fn a_link_that_leaves_through_another_link_is_said() {
    let (_dir, root) = project();
    let report = after(&root, || {
        symlink(".", root.join("d")).unwrap();
        symlink("d/..", root.join("out")).unwrap();
        symlink("../gone", root.join("dangling")).unwrap();
    });
    for name in ["out", "dangling"] {
        let said = format!("\"{name}\" (a link out of the project)");
        assert!(report.created.contains(&said), "{name}: {report:?}");
    }
}

#[test]
fn a_folder_swapped_for_a_link_is_not_listed() {
    let (dir, root) = project();
    put(&root, "real/a", "1");
    symlink(dir.path(), root.join("link")).unwrap();
    assert_eq!(listed(&root.join("link")).map(|l| l.len()), Some(0));
    assert_eq!(listed(&root.join("real")).map(|l| l.len()), Some(1));
}

#[test]
fn a_folder_closed_before_the_run_is_told_apart_from_one_the_run_closed() {
    let (_dir, root) = project();
    put(&root, "old/a", "1");
    put(&root, "opened/a", "1");
    put(&root, "new/a", "1");
    mode(&root.join("old"), 0o000);
    mode(&root.join("opened"), 0o000);
    let before = look(&root);
    mode(&root.join("opened"), 0o755);
    put(&root, "opened/Makefile", "evil");
    mode(&root.join("new"), 0o000);
    let report = compare(&before, &look(&root));
    for name in ["old", "new"] {
        mode(&root.join(name), 0o755);
    }
    let said = all(&report);
    for line in [
        "files not compared: could still not look inside \"old\"",
        "files not compared: could not look inside \"new\"",
        "files not compared: could not look inside \"opened\" before the command: \
         what changed in it is not known",
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }
    assert!(report.changed_something(), "{report:?}");
}

#[test]
fn what_was_not_looked_at_alone_is_no_change() {
    let (_dir, root) = project();
    put(&root, "target/a", "1");
    put(&root, "old/a", "1");
    mode(&root.join("old"), 0o000);
    let report = after(&root, || {});
    mode(&root.join("old"), 0o755);
    assert!(!report.lines().is_empty());
    assert!(!report.changed_something(), "{report:?}");
}

#[test]
fn the_programs_of_node_modules_get_one_line() {
    let (_dir, root) = project();
    put(&root, "node_modules/x/a", "1");
    let report = after(&root, || {
        for n in 0..12 {
            put(&root, &format!("node_modules/.bin/t{n}"), "1");
            put(&root, &format!("sub/node_modules/.bin/u{n}"), "1");
        }
    });
    assert_eq!(
        report.later,
        ["24 programs in node_modules/.bin changed; they can run later outside the sandbox"]
    );
    assert!(report.created.is_empty(), "{report:?}");
}

// What the link names does not exist yet: `..` still leaves from where the
// link before it leads.
#[test]
fn a_dangling_link_that_leaves_through_another_link_is_said() {
    let (_dir, root) = project();
    let report = after(&root, || {
        symlink(".", root.join("d")).unwrap();
        symlink("d/../made_later", root.join("out")).unwrap();
        symlink("d/made_later", root.join("in")).unwrap();
    });
    let said = r#""out" (a link out of the project)"#.to_owned();
    assert!(report.created.contains(&said), "{report:?}");
    assert!(report.created.contains(&r#""in""#.to_owned()), "{report:?}");
}

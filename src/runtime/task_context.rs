//! Reads the context files of a task's loadout for its chat. The paths come
//! from the repo's `.lzr/tasks.json`, so they are untrusted: each one goes
//! through the same judgment and open as the chat's own read tool, kept inside
//! the task's worktree.

use std::{path::Path, sync::atomic::AtomicBool};

use super::{
    run_check::process_env,
    tools::{
        Failure, Limits, ToolEnv,
        fs::{NO_CUT_MARKER, READ_MARKER, Within, execute_within},
    },
};
use crate::core::{
    ai::{
        loadout::{
            context::{ContextReport, Left},
            parse::valid_path,
        },
        memory::redact::redact,
        tools::Call,
    },
    tasks::{
        TaskId,
        context::{ContextFile, FILE_BYTES, render_context},
    },
};

/// The files of `paths` that can be given, each masked and cut to
/// [`FILE_BYTES`], and what became of every one. `env.origin` is the task's
/// worktree: no path may leave it.
pub fn read(env: &ToolEnv, paths: &[String]) -> (Vec<ContextFile>, ContextReport) {
    let limits = Limits {
        read_bytes: FILE_BYTES,
        ..Limits::default()
    };
    let (mut files, mut report) = (Vec::new(), ContextReport::default());
    for (i, path) in paths.iter().enumerate() {
        let at = i + 1;
        let call = Call::ReadFile {
            path: path.clone(),
            lines: None,
        };
        let cancel = AtomicBool::new(false);
        let got = if valid_path(path) {
            execute_within(&call, env, &limits, &cancel, None, Within::Root)
        } else {
            report.left.push((at, Left::Path));
            continue;
        };
        match got {
            Ok(text) => {
                report.cut +=
                    usize::from(text.contains(READ_MARKER) || text.contains(NO_CUT_MARKER));
                files.push(ContextFile {
                    at,
                    path: path.clone(),
                    text,
                });
            }
            Err(Failure::NotText | Failure::Sqlite) => report.left.push((at, Left::NotText)),
            Err(Failure::Refused)
                if !env.origin.join(path).is_symlink() && !env.origin.join(path).exists() =>
            {
                report.left.push((at, Left::Missing));
            }
            Err(Failure::Refused) => report.left.push((at, Left::Outside)),
            Err(_) => report.left.push((at, Left::Unreadable)),
        }
    }
    report.given = files.len();
    (files, report)
}

/// What the read tools judge paths by, with the worktree `root` as the origin.
pub fn env_in(root: &Path) -> ToolEnv {
    ToolEnv {
        origin: root.to_path_buf(),
        ..process_env()
    }
}

/// The block for a chat's input line and the report: the files of `paths` read
/// in `env.origin`, and the task note when the loadout asked for it. In the
/// `folder` of a board with no repository nothing speaks of a worktree.
pub fn give(
    env: &ToolEnv,
    id: TaskId,
    (paths, folder): (&[String], bool),
    title: Option<&str>,
    note: Option<&str>,
) -> (Option<String>, ContextReport) {
    let (files, mut report) = read(env, paths);
    if folder {
        let outside = report.left.iter_mut().filter(|l| l.1 == Left::Outside);
        outside.for_each(|l| l.1 = Left::OutsideFolder);
    }
    block((id, folder), title, note, files, report)
}

/// The block of `files` and the note, and the report with the files that did
/// not fit in it moved from given to left. `None` when there is nothing to
/// give: no file was read and no note was asked for.
pub fn block(
    (id, folder): (TaskId, bool),
    title: Option<&str>,
    note: Option<&str>,
    files: Vec<ContextFile>,
    mut report: ContextReport,
) -> (Option<String>, ContextReport) {
    let (title, note) = (title.map(|t| redact(t).text), note.map(|n| redact(n).text));
    let empty = |t: &Option<String>| t.as_deref().is_none_or(str::is_empty);
    if files.is_empty() && empty(&title) && empty(&note) {
        return (None, report);
    }
    let made = render_context((id, folder), title.as_deref(), note.as_deref(), &files);
    let kept = files.len() - made.left_out;
    let cut = |f: &&ContextFile| f.text.contains(READ_MARKER) || f.text.contains(NO_CUT_MARKER);
    report.cut = files[..kept].iter().filter(cut).count();
    report
        .left
        .extend(files[kept..].iter().map(|f| (f.at, Left::Room)));
    report.left.sort_by_key(|(at, _)| *at);
    report.given = kept;
    (Some(made.text), report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{ai::loadout::context::Left, tasks::context::BLOCK_CHARS};
    use std::{fs, os::unix::fs::symlink};

    struct Rig {
        _dir: tempfile::TempDir,
        env: ToolEnv,
        wt: std::path::PathBuf,
    }

    /// A home with a worktree in it and a file next to the worktree.
    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        let wt = home.join("dev/wt");
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::write(home.join("dev/outside.txt"), "outside").unwrap();
        let env = ToolEnv {
            home: Some(home.clone().into()),
            xdg_config_home: None,
            xdg_data_home: None,
            origin: wt.clone(),
            drives: Default::default(),
            drive_grant: None,
        };
        Rig { _dir: dir, env, wt }
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| (*p).to_owned()).collect()
    }

    fn left(report: &crate::core::ai::loadout::context::ContextReport) -> Vec<(usize, Left)> {
        report.left.clone()
    }

    #[test]
    fn file_inside_worktree_masked() {
        let r = rig();
        fs::create_dir_all(r.wt.join("docs")).unwrap();
        fs::write(r.wt.join("docs/spec.md"), "# Spec\nbody\n").unwrap();
        let (files, report) = read(&r.env, &paths(&["docs/spec.md"]));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "docs/spec.md");
        assert_eq!(files[0].text, "# Spec\nbody\n");
        assert_eq!((report.given, report.cut, left(&report)), (1, 0, vec![]));
    }

    #[test]
    fn a_filler_token_is_masked() {
        let r = rig();
        let token = "sk-AAAAAAAAAAAAAAAAAAAAZZZZZZZZZZZZZZZZZZZZ";
        fs::write(r.wt.join("a.txt"), format!("key = {token}\n")).unwrap();
        let (files, _) = read(&r.env, &paths(&["a.txt"]));
        assert_eq!(files.len(), 1);
        assert!(!files[0].text.contains("AAAAAAAAAA"), "{}", files[0].text);
        assert!(files[0].text.contains("[REDACTED]"), "{}", files[0].text);
    }

    #[test]
    fn symlink_escape_refused() {
        let r = rig();
        symlink(r.wt.join("../outside.txt"), r.wt.join("link.txt")).unwrap();
        symlink(r.wt.join(".."), r.wt.join("up")).unwrap();
        let (files, report) = read(&r.env, &paths(&["link.txt", "up/outside.txt"]));
        assert!(files.is_empty(), "{files:?}");
        assert_eq!(left(&report), vec![(1, Left::Outside), (2, Left::Outside)]);
    }

    #[test]
    fn dotdot_and_absolute_refused_before_any_read() {
        let r = rig();
        let abs = r.wt.join("a.txt");
        fs::write(&abs, "x").unwrap();
        let (files, report) = read(
            &r.env,
            &paths(&[
                "../outside.txt",
                "docs/../../outside.txt",
                abs.to_str().unwrap(),
                "~/x",
            ]),
        );
        assert!(files.is_empty());
        assert_eq!(
            left(&report),
            vec![
                (1, Left::Path),
                (2, Left::Path),
                (3, Left::Path),
                (4, Left::Path)
            ]
        );
    }

    #[test]
    fn directory_fifo_and_socket_refused() {
        let r = rig();
        fs::create_dir(r.wt.join("dir")).unwrap();
        let fifo = std::ffi::CString::new(r.wt.join("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let _socket = std::os::unix::net::UnixListener::bind(r.wt.join("sock")).unwrap();
        let (files, report) = read(&r.env, &paths(&["dir", "pipe", "sock"]));
        assert!(files.is_empty());
        assert_eq!(
            left(&report),
            vec![(1, Left::Outside), (2, Left::Outside), (3, Left::Outside)]
        );
    }

    #[test]
    fn a_secret_file_in_the_worktree_is_refused_and_a_missing_one_is_said() {
        let r = rig();
        fs::create_dir_all(r.wt.join(".ssh")).unwrap();
        fs::write(r.wt.join(".ssh/id_rsa"), "PRIVATE").unwrap();
        fs::write(r.wt.join("ok.txt"), "fine").unwrap();
        let (files, report) = read(&r.env, &paths(&[".ssh/id_rsa", "gone.txt", "ok.txt"]));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "ok.txt");
        assert_eq!(report.given, 1);
        assert_eq!(left(&report), vec![(1, Left::Outside), (2, Left::Missing)]);
    }

    #[test]
    fn a_file_over_the_cap_is_cut_and_said() {
        let r = rig();
        fs::write(r.wt.join("big.txt"), "word ".repeat(5000)).unwrap();
        let (files, report) = read(&r.env, &paths(&["big.txt"]));
        assert_eq!((report.given, report.cut), (1, 1));
        assert!(
            files[0].text.len() <= FILE_BYTES + 100,
            "{}",
            files[0].text.len()
        );
        assert!(files[0].text.contains("[truncated"));
    }

    #[test]
    fn non_utf8_refused() {
        let r = rig();
        fs::write(r.wt.join("bin"), [0xff, 0xfe, 0x00, 0x41]).unwrap();
        let (files, report) = read(&r.env, &paths(&["bin"]));
        assert!(files.is_empty());
        assert_eq!(left(&report), vec![(1, Left::NotText)]);
    }

    #[test]
    fn the_total_is_capped_and_the_report_says_what_did_not_fit() {
        let r = rig();
        for name in ["a", "b", "c", "d"] {
            fs::write(r.wt.join(name), "z".repeat(3000)).unwrap();
        }
        let (files, report) = read(&r.env, &paths(&["a", "b", "c", "d"]));
        let (text, report) = block((TaskId(5), false), None, None, files, report);
        let text = text.unwrap();
        assert!(text.chars().count() <= BLOCK_CHARS);
        assert_eq!(report.given, 2);
        assert_eq!(left(&report), vec![(3, Left::Room), (4, Left::Room)]);
    }

    #[test]
    fn the_report_holds_no_path_and_no_content() {
        let r = rig();
        fs::write(r.wt.join("secret-token.md"), "secret-token body").unwrap();
        let (files, report) = read(&r.env, &paths(&["secret-token.md", "secret-token-gone.md"]));
        let (_, report) = block(
            (TaskId(5), false),
            None,
            Some("secret-token"),
            files,
            report,
        );
        let said = format!("{} {report:?}", report.summary());
        assert!(!said.contains("secret-token"), "{said}");
    }

    // Only a file that is in the block counts as cut and given.
    #[test]
    fn a_cut_file_that_did_not_fit_is_not_counted() {
        let r = rig();
        for name in ["a", "b"] {
            fs::write(r.wt.join(name), "z".repeat(3000)).unwrap();
        }
        fs::write(r.wt.join("c"), "word ".repeat(5000)).unwrap();
        let (files, report) = read(&r.env, &paths(&["a", "b", "c"]));
        let (_, report) = block((TaskId(5), false), None, None, files, report);
        assert_eq!((report.given, report.cut), (2, 0));
        assert_eq!(left(&report), vec![(3, Left::Room)]);
        // The same file alone is in the block, cut.
        let (files, report) = read(&r.env, &paths(&["c"]));
        let (_, report) = block((TaskId(5), false), None, None, files, report);
        assert_eq!((report.given, report.cut), (1, 1));
    }

    // A task with a title and nothing else still gives a block, masked.
    #[test]
    fn a_title_alone_gives_a_block_with_the_secret_masked() {
        let token = "sk-AAAAAAAAAAAAAAAAAAAAZZZZZZZZZZZZZZZZZZZZ";
        let title = format!("Rotate {token}");
        let (text, report) = block(
            (TaskId(5), false),
            Some(&title),
            None,
            Vec::new(),
            ContextReport::default(),
        );
        let text = text.expect("a block for the title");
        assert!(text.contains("title: Rotate "), "{text}");
        assert!(!text.contains("AAAAAAAAAA"), "{text}");
        assert_eq!(report, ContextReport::default());
        // No title, no note and no file: nothing to give.
        let none = block(
            (TaskId(5), false),
            None,
            None,
            Vec::new(),
            ContextReport::default(),
        );
        assert_eq!(none.0, None);
    }

    #[test]
    fn a_task_of_a_plain_folder_hears_nothing_of_a_worktree() {
        let r = rig();
        symlink("../outside.txt", r.wt.join("out")).unwrap();
        let give = |folder| {
            let paths = paths(&["out"]);
            give(&r.env, TaskId(5), (&paths, folder), Some("Blog"), None)
        };
        let (text, report) = give(true);
        let said = format!("{} {}", text.unwrap(), report.summary()).to_lowercase();
        for word in ["git", "worktree", "repo", "checkout"] {
            assert!(!said.contains(word), "{word}: {said}");
        }
        assert!(said.contains("title: blog") && said.contains("outside the folder"));
        let (text, report) = give(false);
        assert!(text.unwrap().contains("not in this worktree"));
        assert!(report.summary().contains("outside the worktree"));
    }
}

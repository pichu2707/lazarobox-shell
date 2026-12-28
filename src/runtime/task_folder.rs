//! Where the board opened in a folder keeps its tasks: the repository the
//! folder is in or, with none, the folder itself. Reads only.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{folder, run_check::process_env, tools::ToolEnv, workspace};
use crate::core::width::last;
use crate::core::{
    ai::{
        chat::folder::{Refusal, Verdict},
        memory::local::STORE_DIR,
    },
    tasks::{board_view::line, store::TASKS_FILE},
};

/// The folder whose `.lzr/` holds the tasks of a board.
pub struct Place {
    pub root: PathBuf,
    /// It is no git repository.
    pub plain: bool,
    /// See `LocalReply::Tasks`.
    pub other: Option<PathBuf>,
}

/// The place of the tasks of `cwd`, or why it takes none. A repository that is
/// not `home` keeps them at its root. Any other folder must be one a chat may
/// work in: its tasks are those of the nearest folder up that has a board and
/// passes the same check, else its own.
pub fn place(home: Option<&Path>, cwd: &Path) -> Result<Place, String> {
    if let Some((root, _)) = workspace::memory_root(cwd, home) {
        let other = cwd.canonicalize().ok().and_then(|cwd| {
            let mut up = cwd.ancestors().take(workspace::WALK_LIMIT);
            // Up to the root of the checkout, which is the board's own.
            up.by_ref()
                .take_while(|dir| !dir.join(".git").exists())
                .find(|dir| has_board(dir))
                .map(Path::to_path_buf)
        });
        return Ok(Place {
            root,
            plain: false,
            other,
        });
    }
    let env = ToolEnv {
        home: home.map(|home| home.as_os_str().to_owned()),
        ..process_env()
    };
    let concrete = |dir: &Path| match folder::probe(&env, dir) {
        Ok(p) if p.verdict == Verdict::Concrete => Ok(p.path),
        other => Err(other.map(|p| p.verdict)),
    };
    let own = concrete(cwd).map_err(|why| refusal(home, cwd, why))?;
    let mut up = own.ancestors().take(workspace::WALK_LIMIT);
    let found = up.find(|dir| has_board(dir) && concrete(dir).is_ok());
    let root = found.unwrap_or(&own).to_path_buf();
    Ok(Place {
        other: (root != own).then_some(own),
        plain: true,
        root,
    })
}

/// Whether `dir` holds a tasks file, with no link on the way to it.
fn has_board(dir: &Path) -> bool {
    let kind = |path: PathBuf| fs::symlink_metadata(path).map(|m| m.file_type());
    let lzr = dir.join(STORE_DIR);
    kind(lzr.join(TASKS_FILE)).is_ok_and(|t| t.is_file()) && kind(lzr).is_ok_and(|t| t.is_dir())
}

/// The columns of a link's target the notice keeps, from its end.
const TARGET_COLS: usize = 100;

/// Why the tasks of `root` are not touched, and what to do: a link would lead
/// the read or the write out of the folder. The target is the link's own, so it
/// can come from a cloned repository: cleaned, masked and shortened.
pub fn linked(root: &Path) -> Option<String> {
    let mut path = root.to_path_buf();
    let file = format!("{STORE_DIR}/{TASKS_FILE}");
    let parts = [
        (STORE_DIR, STORE_DIR, "folder"),
        (TASKS_FILE, file.as_str(), "file"),
    ];
    parts.into_iter().find_map(|(part, named, kind)| {
        path.push(part);
        let target = std::fs::read_link(&path).ok()?;
        let target = last(&line(&target.to_string_lossy()), TARGET_COLS);
        Some(format!(
            "{named} is a link; refused: replace it with a real {kind}; the tasks are in {target}"
        ))
    })
}

fn refusal(home: Option<&Path>, cwd: &Path, why: Result<Verdict, Refusal>) -> String {
    let real = |path: &Path| path.canonicalize().ok();
    let at_home = home.is_some_and(|home| real(home) == real(cwd));
    let name = [cwd.display().to_string(), "~".to_owned()][usize::from(at_home)].clone();
    let why = match why {
        Ok(Verdict::Outside) => "is outside your home folder",
        Ok(_) | Err(Refusal::Root) => "is too broad for tasks",
        Err(Refusal::NotFound | Refusal::NotAFolder) => "is not a folder any more",
        Err(Refusal::NotAllowed) => "is a protected folder",
    };
    format!("{name} {why}; open the board from a project folder")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A home with the folder `proj/src` in it, outside any repository.
    fn rig() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        fs::create_dir_all(home.join("proj/src")).unwrap();
        let proj = home.join("proj");
        (dir, home, proj)
    }

    fn board_in(dir: &Path) {
        fs::create_dir_all(dir.join(".lzr")).unwrap();
        fs::write(dir.join(".lzr/tasks.json"), "{}").unwrap();
    }

    fn root(home: &Path, cwd: &Path) -> (PathBuf, bool) {
        let place = place(Some(home), cwd).unwrap_or_else(|why| panic!("{cwd:?}: {why}"));
        (place.root, place.plain)
    }

    #[test]
    fn a_folder_with_no_repository_keeps_its_own_tasks() {
        let (_dir, home, proj) = rig();
        assert_eq!(root(&home, &proj), (proj.clone(), true));
        assert_eq!(root(&home, &proj.join("src")), (proj.join("src"), true));
        // By its real path, also through a link.
        symlink(&proj, home.join("link")).unwrap();
        assert_eq!(root(&home, &home.join("link")), (proj, true));
    }

    #[test]
    fn a_subfolder_uses_the_nearest_board_above_it() {
        let (_dir, home, proj) = rig();
        board_in(&proj);
        assert_eq!(root(&home, &proj.join("src")), (proj.clone(), true));
        board_in(&proj.join("src"));
        assert_eq!(root(&home, &proj.join("src")), (proj.join("src"), true));
    }

    #[test]
    fn a_board_above_is_judged_like_the_folder_itself() {
        let (dir, home, proj) = rig();
        // One left in the home, or above it, is no board of a project.
        board_in(&home);
        board_in(&dir.path().canonicalize().unwrap());
        assert_eq!(root(&home, &proj), (proj, true));
    }

    #[test]
    fn a_board_above_reached_by_a_link_is_not_used() {
        for link_file in [false, true] {
            let (_dir, home, proj) = rig();
            let other = home.join("other");
            board_in(&other);
            if link_file {
                fs::create_dir(proj.join(".lzr")).unwrap();
                symlink(other.join(".lzr/tasks.json"), proj.join(".lzr/tasks.json")).unwrap();
            } else {
                symlink(other.join(".lzr"), proj.join(".lzr")).unwrap();
            }
            let src = proj.join("src");
            assert_eq!(root(&home, &src), (src, true), "{link_file}");
            assert!(linked(&proj).is_some_and(|why| why.contains("is a link")));
        }
    }

    #[test]
    fn a_repository_keeps_its_tasks_at_its_root() {
        let (_dir, home, proj) = rig();
        fs::create_dir(proj.join(".git")).unwrap();
        board_in(&proj.join("src"));
        assert_eq!(root(&home, &proj.join("src")), (proj, false));
    }

    fn other(home: &Path, cwd: &Path) -> Option<PathBuf> {
        place(Some(home), cwd).ok().unwrap().other
    }

    #[test]
    fn a_board_above_names_the_folder_that_was_opened() {
        let (_dir, home, proj) = rig();
        let src = proj.join("src");
        assert_eq!(other(&home, &src), None);
        board_in(&proj);
        assert_eq!(other(&home, &proj), None);
        assert_eq!(other(&home, &src), Some(src));
        // By its real path: a link to the folder of the board is that folder.
        symlink(&proj, home.join("link")).unwrap();
        assert_eq!(other(&home, &home.join("link")), None);
    }

    #[test]
    fn a_repository_names_the_nearest_folder_in_it_that_kept_tasks() {
        let (_dir, home, proj) = rig();
        let deep = proj.join("src/deep");
        fs::create_dir(&deep).unwrap();
        fs::create_dir(proj.join(".git")).unwrap();
        // Its own board, and one above it, are not that.
        board_in(&home);
        board_in(&proj);
        assert_eq!(other(&home, &deep), None);
        assert_eq!(other(&home, &proj), None);
        board_in(&proj.join("src"));
        assert_eq!(other(&home, &deep), Some(proj.join("src")));
        assert_eq!(other(&home, &proj.join("src")), Some(proj.join("src")));
        assert_eq!(other(&home, &proj), None, "not on the way");
    }

    #[test]
    fn a_repository_at_home_leaves_the_folders_in_it_plain() {
        let (_dir, home, proj) = rig();
        fs::create_dir(home.join(".git")).unwrap();
        assert_eq!(root(&home, &proj), (proj, true));
    }

    #[test]
    fn broad_and_protected_folders_are_refused_in_plain_words() {
        let (dir, home, _) = rig();
        fs::create_dir(home.join(".ssh")).unwrap();
        // Not `/tmp`: only where temp folders are under it is it above the home.
        let above = dir.path().canonicalize().unwrap();
        let too_broad = format!("{} is too broad for tasks", above.display());
        let outside = above.join("srv");
        fs::create_dir(&outside).unwrap();
        // A board there changes nothing.
        board_in(&home);
        board_in(&outside);
        let cases = [
            (home.clone(), "~ is too broad for tasks"),
            (PathBuf::from("/"), "/ is too broad for tasks"),
            (above, too_broad.as_str()),
            (outside, "srv is outside your home folder"),
            (home.join(".ssh"), ".ssh is a protected folder"),
            (home.join("gone"), "gone is not a folder any more"),
        ];
        for (cwd, said) in cases {
            let why = place(Some(&home), &cwd).err().expect("refused");
            assert!(why.contains(said), "{why}");
            assert!(why.ends_with("; open the board from a project folder"));
            assert!(!why.contains("git") && !why.contains("repo"), "{why}");
        }
        assert!(place(None, &home).is_err(), "no home, no plain folder");
    }

    #[test]
    fn a_links_target_is_cleaned_and_shortened_in_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let target = format!("/x/\u{202e}\n{}/end-of-target", "a".repeat(200));
        symlink(&target, dir.path().join(".lzr")).unwrap();
        let why = linked(dir.path()).unwrap();
        assert!(!why.contains(['\n', '\u{202e}']), "{why:?}");
        assert!(why.ends_with("a/end-of-target"), "{why}");
        assert!(why.chars().count() < 180, "{why}");
    }
}

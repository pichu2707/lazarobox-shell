use super::*;
use crate::core::ai::chat::folder::{Probed, Purpose, Verdict};
use crate::core::ai::config::RepoPolicy;
use crate::runtime::tools::ToolEnv;
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    env: ToolEnv,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for sub in ["home/project/src", "home/.ssh", "srv/x"] {
        fs::create_dir_all(root.join(sub)).unwrap();
    }
    fs::write(root.join("home/note.txt"), "x").unwrap();
    symlink(root.join("home/project"), root.join("home/link")).unwrap();
    let env = ToolEnv {
        drives: Default::default(),
        drive_grant: None,
        home: Some(root.join("home").into_os_string()),
        xdg_config_home: None,
        xdg_data_home: None,
        origin: PathBuf::from("/"),
    };
    Fixture {
        _dir: dir,
        root,
        env,
    }
}

#[test]
fn a_symlink_is_resolved_to_its_target() {
    let f = fixture();
    let got = probe(&f.env, &f.root.join("home/link")).unwrap();
    assert_eq!(got.path, f.root.join("home/project"));
    assert_eq!(got.verdict, Verdict::Concrete);
}

#[test]
fn a_bad_path_is_refused_with_its_reason() {
    let f = fixture();
    let home = f.root.join("home");
    let refused = |path: &Path| probe(&f.env, path).unwrap_err();
    assert_eq!(refused(&home.join("nope")), Refusal::NotFound);
    assert_eq!(refused(&home.join("note.txt")), Refusal::NotAFolder);
    assert_eq!(refused(&home.join(".ssh")), Refusal::NotAllowed);
    assert_eq!(refused(Path::new("/")), Refusal::Root);
}

#[test]
fn broad_folders_keep_their_verdict() {
    let f = fixture();
    let verdict = |path: &Path| probe(&f.env, path).unwrap().verdict;
    assert_eq!(verdict(&f.root.join("home")), Verdict::Home);
    assert_eq!(verdict(&f.root), Verdict::AboveHome);
    assert_eq!(verdict(&f.root.join("srv/x")), Verdict::Outside);
}

#[test]
fn no_home_refuses_everything_like_the_tools() {
    let f = fixture();
    let env = ToolEnv {
        drives: Default::default(),
        drive_grant: None,
        home: None,
        ..f.env.clone()
    };
    assert_eq!(
        probe(&env, &f.root.join("home/project")).unwrap_err(),
        Refusal::NotAllowed
    );
}

#[test]
fn root_is_root_even_without_home_and_a_relative_path_is_not_found() {
    let f = fixture();
    let env = ToolEnv {
        drives: Default::default(),
        drive_grant: None,
        home: None,
        ..f.env.clone()
    };
    assert_eq!(probe(&env, Path::new("/")).unwrap_err(), Refusal::Root);
    // Never resolved against the process cwd.
    assert_eq!(
        probe(&f.env, Path::new("home")).unwrap_err(),
        Refusal::NotFound
    );
    assert_eq!(
        probe(&f.env, Path::new(".")).unwrap_err(),
        Refusal::NotFound
    );
}

#[tokio::test]
async fn a_probe_that_hangs_answers_not_found_after_the_bound() {
    let slow = || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        Ok(Probed {
            path: PathBuf::from("/late"),
            verdict: Verdict::Concrete,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        })
    };
    let started = std::time::Instant::now();
    let got = bounded(std::time::Duration::from_millis(30), slow).await;
    assert_eq!(got, Err(Refusal::NotFound));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(TIMEOUT, std::time::Duration::from_secs(3));
}

#[tokio::test]
async fn a_prober_answers_off_the_loop_through_its_channel() {
    let f = fixture();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.start(pane, f.root.join("home/project"), Purpose::Cd(1));
    let Some(Answer::Probed(got_pane, purpose, result)) = rx.recv().await else {
        panic!("expected a probe answer");
    };
    assert_eq!((got_pane, purpose), (pane, Purpose::Cd(1)));
    assert_eq!(result.unwrap().verdict, Verdict::Concrete);
}

#[tokio::test]
async fn a_prober_answers_the_candidates_and_the_completions_through_its_channel() {
    let f = git_fixture();
    let home = f.root.join("home");
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.start_many(
        pane,
        7,
        vec![(Source::PaneRoot, home.join("project/src"))],
        true,
    );
    let Some(Answer::Many(got, 7, found, false)) = rx.recv().await else {
        panic!("expected the candidates");
    };
    assert_eq!(got, pane);
    assert_eq!(found[0].1.as_ref().unwrap().path, home.join("project"));
    prober.start_completion(pane, 7, "~/pro".into(), home, "pro".into());
    let Some(Answer::Completed(got, 7, text, found)) = rx.recv().await else {
        panic!("expected the completions");
    };
    assert_eq!(
        (got, text.as_str(), found.names),
        (pane, "~/pro", vec!["project".to_owned()])
    );
}

// The verdict must match the building blocks the tool host judges a root by
// (`root_of`: a directory that is not HOME and passes `judge_real`;
// `concrete_root`: a folder that does not hold HOME). Those two are private
// to the host, so their expressions are repeated here on purpose.
#[test]
fn the_verdict_matches_the_tool_root_policy() {
    let f = fixture();
    let roots = crate::runtime::tools::fs::load_roots(&f.env).unwrap();
    for sub in [
        "home/project",
        "home/project/src",
        "home/.ssh",
        "home",
        "srv/x",
        "",
    ] {
        let dir = f.root.join(sub);
        let real = dir.canonicalize().unwrap();
        let tool_root = real.is_dir() && real != roots.home() && roots.judge_real(&real);
        let concrete = !roots.home().starts_with(&real);
        let got = probe(&f.env, &dir);
        let is_concrete = matches!(&got, Ok(p) if p.verdict == Verdict::Concrete);
        assert_eq!(is_concrete, tool_root, "{sub}");
        let broad_home =
            matches!(&got, Ok(p) if matches!(p.verdict, Verdict::Home | Verdict::AboveHome));
        assert_eq!(broad_home, !concrete, "{sub}");
    }
}

// ---- the picker's data sources (chat-folder, PR B1) -------------------------

use crate::core::ai::chat::folder_picker::{Completion, Source, merge};
use crate::core::ai::tools::paths::SecretRoots;

fn roots_of(f: &Fixture) -> SecretRoots {
    crate::runtime::tools::fs::load_roots(&f.env).unwrap()
}

fn probe_many(
    f: &Fixture,
    paths: &[(Source, PathBuf)],
    git: bool,
) -> Vec<(Source, Result<Probed, Refusal>)> {
    let roots = roots_of(f);
    paths
        .iter()
        .filter_map(|(source, path)| candidate(&roots, *source, path, git).map(|r| (*source, r)))
        .collect()
}

fn listed(f: &Fixture, dir: &Path, prefix: &str) -> Vec<String> {
    complete(&roots_of(f), dir, prefix).names
}

/// The fixture plus a git repository, a worktree (its `.git` is a file), a
/// plain folder, and a dotfiles repo in HOME itself.
fn git_fixture() -> Fixture {
    let f = fixture();
    let home = f.root.join("home");
    for sub in [
        "project/.git",
        "project/src/deep",
        "wt/sub",
        "plain/x",
        ".git",
    ] {
        fs::create_dir_all(home.join(sub)).unwrap();
    }
    fs::write(home.join("wt/.git"), "gitdir: /elsewhere").unwrap();
    f
}

#[test]
fn the_walk_finds_a_repository_or_a_worktree_and_stops_below_home() {
    let f = git_fixture();
    let home = f.root.join("home");
    let walk = |sub: &str| walk_git(&home, &home.join(sub));
    assert_eq!(walk("project/src/deep"), Some(home.join("project")));
    assert_eq!(walk("project"), Some(home.join("project")));
    assert_eq!(walk("wt/sub"), Some(home.join("wt")));
    // HOME has a `.git` and is still never a root.
    assert_eq!(walk("plain/x"), None);
    assert_eq!(walk_git(&home, &home), None);
    assert_eq!(walk_git(&home, &f.root.join("srv/x")), None);
    assert_eq!(walk_git(&home, Path::new("/")), None);
    assert_eq!(walk("gone"), None);
}

#[test]
fn many_paths_are_judged_one_by_one() {
    let f = git_fixture();
    let home = f.root.join("home");
    let got = probe_many(
        &f,
        &[
            (Source::Recent, home.join("project")),
            (Source::Recent, home.clone()),
            (Source::Recent, Path::new("/").to_path_buf()),
            (Source::Recent, home.join("gone")),
            (Source::LastShell, home.join(".ssh")),
        ],
        false,
    );
    let verdicts: Vec<_> = got
        .iter()
        .map(|(_, r)| r.as_ref().map(|p| p.verdict).map_err(|e| *e))
        .collect();
    assert_eq!(
        verdicts,
        [
            Ok(Verdict::Concrete),
            Ok(Verdict::Home),
            Err(Refusal::Root),
            Err(Refusal::NotFound),
            Err(Refusal::NotAllowed),
        ]
    );
    assert_eq!(got[4].0, Source::LastShell);
}

#[test]
fn the_git_walk_moves_pane_folders_to_their_root_and_drops_the_rest() {
    let f = git_fixture();
    let home = f.root.join("home");
    let got = probe_many(
        &f,
        &[
            (Source::PaneRoot, home.join("project/src/deep")),
            (Source::PaneRoot, home.join("plain/x")),
            (Source::Recent, home.join("plain")),
        ],
        true,
    );
    let paths: Vec<_> = got
        .iter()
        .map(|(s, r)| (*s, r.as_ref().unwrap().path.clone()))
        .collect();
    assert_eq!(
        paths,
        [
            (Source::PaneRoot, home.join("project")),
            (Source::Recent, home.join("plain")),
        ]
    );
}

#[test]
fn what_the_picker_lists_is_only_what_the_validator_calls_concrete() {
    let f = git_fixture();
    let home = f.root.join("home");
    let found = probe_many(
        &f,
        &[
            (Source::Recent, home.clone()),
            (Source::Recent, f.root.clone()),
            (Source::Recent, Path::new("/").to_path_buf()),
            (Source::Recent, Path::new("/usr").to_path_buf()),
            (Source::Recent, f.root.join("srv/x")),
            (Source::Recent, home.join("gone")),
            (Source::Recent, home.join(".ssh")),
            (Source::Recent, home.join("project/src")),
            (Source::LastShell, home.join("link")),
        ],
        false,
    );
    let rows = merge(found);
    let listed: Vec<_> = rows.iter().map(|r| r.path.clone()).collect();
    // `link` is a symlink to `project`, listed under its real path.
    assert_eq!(listed, [home.join("project/src"), home.join("project")]);
}

#[test]
fn completion_lists_directories_only_and_hides_dot_folders_unless_asked() {
    let f = fixture();
    let home = f.root.join("home");
    for sub in ["alpha", "alps", "beta", ".alpine"] {
        fs::create_dir_all(home.join(sub)).unwrap();
    }
    fs::write(home.join("alpha.txt"), "x").unwrap();
    assert_eq!(listed(&f, &home, "al"), ["alpha", "alps"]);
    assert_eq!(
        listed(&f, &home, ""),
        ["alpha", "alps", "beta", "link", "project"]
    );
    assert_eq!(listed(&f, &home, ".al"), [".alpine"]);
    assert_eq!(listed(&f, &home, "zzz"), Vec::<String>::new());
    assert!(listed(&f, &home.join("nope"), "").is_empty());
    assert!(listed(&f, &home.join("note.txt"), "").is_empty());
}

#[test]
fn completion_is_capped() {
    let f = fixture();
    let home = f.root.join("home");
    for n in 0..COMPLETIONS_MAX + 10 {
        fs::create_dir_all(home.join(format!("d{n:03}"))).unwrap();
    }
    let got = listed(&f, &home, "d");
    assert_eq!(got.len(), COMPLETIONS_MAX);
    assert_eq!(got[0], "d000");
}

#[tokio::test]
async fn one_stalled_candidate_does_not_take_the_others_with_it() {
    use std::time::{Duration, Instant};
    let items = vec![
        (Source::LastUsed, PathBuf::from("/h/ok")),
        (Source::Recent, PathBuf::from("/h/hangs")),
        (Source::PaneRoot, PathBuf::from("/h/skipped")),
        (Source::LastShell, PathBuf::from("/h/also-ok")),
    ];
    let work = |source, path: &Path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        match name {
            "hangs" => std::thread::sleep(Duration::from_secs(3)),
            "skipped" => return None,
            _ => {}
        }
        Some(Ok(Probed {
            path: path.to_path_buf(),
            verdict: if source == Source::LastUsed {
                Verdict::Concrete
            } else {
                Verdict::Home
            },
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }))
    };
    let started = Instant::now();
    let got = each(items, Duration::from_millis(50), work).await;
    assert!(started.elapsed() < Duration::from_millis(1500));
    let shape: Vec<_> = got.iter().map(|(s, r)| (*s, r.is_ok())).collect();
    assert_eq!(
        shape,
        [
            (Source::LastUsed, true),
            (Source::Recent, false),
            (Source::LastShell, true)
        ]
    );
    assert_eq!(got[1].1, Err(Refusal::NotFound));
}

#[tokio::test]
async fn a_second_request_while_the_first_is_stuck_answers_empty_at_once() {
    let f = git_fixture();
    let home = f.root.join("home");
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    // The earlier requests are still on the disk.
    let _many = prober.many.start().expect("free");
    let _completion = prober.completions.start().expect("free");
    prober.start_many(pane, 1, vec![(Source::Recent, home.join("project"))], false);
    prober.start_completion(pane, 1, "~/".into(), home, String::new());
    let mut seen = 0;
    while seen < 2 {
        match rx.recv().await.expect("an answer") {
            Answer::Many(_, 1, found, busy) => assert!(found.is_empty() && busy),
            Answer::Completed(_, 1, _, found) => assert!(found.busy && found.names.is_empty()),
            other => panic!("unexpected {other:?}"),
        }
        seen += 1;
    }
}

#[tokio::test]
async fn the_flight_frees_when_the_work_ends() {
    let f = fixture();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.start_completion(pane, 1, String::new(), f.root.join("home"), String::new());
    let Some(Answer::Completed(..)) = rx.recv().await else {
        panic!("expected the completions");
    };
    // The answer is sent after the blocking work, so the slot is free again.
    for _ in 0..50 {
        if let Some(held) = prober.completions.start() {
            drop(held);
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the flight was never freed");
}

#[test]
fn completion_never_lists_inside_secret_or_outside_folders() {
    let f = git_fixture();
    let home = f.root.join("home");
    fs::create_dir_all(home.join(".ssh/keys")).unwrap();
    fs::create_dir_all(f.root.join("srv/x/inner")).unwrap();
    assert!(listed(&f, &home.join(".ssh"), "").is_empty());
    assert!(listed(&f, &f.root.join("srv/x"), "").is_empty());
    assert!(listed(&f, Path::new("/usr"), "").is_empty());
    assert!(listed(&f, Path::new("/"), "").is_empty());
}

#[test]
fn completion_skips_links_into_secret_folders_and_names_with_control_characters() {
    let f = git_fixture();
    let home = f.root.join("home");
    symlink(home.join(".ssh"), home.join("innocent")).unwrap();
    fs::create_dir_all(home.join("bad\nname")).unwrap();
    fs::create_dir_all(home.join("good")).unwrap();
    let got = listed(&f, &home, "");
    assert!(got.contains(&"good".to_owned()), "{got:?}");
    assert!(!got.contains(&"innocent".to_owned()), "{got:?}");
    assert!(!got.iter().any(|n| n.contains('\n')), "{got:?}");
}

#[test]
fn completion_examines_a_bounded_number_of_entries() {
    let f = fixture();
    let home = f.root.join("home");
    // None of these may be listed: every one is a link into a secret folder.
    for n in 0..COMPLETIONS_MAX * 4 + 20 {
        symlink(home.join(".ssh"), home.join(format!("l{n:03}"))).unwrap();
    }
    let got = complete(&roots_of(&f), &home, "l");
    assert!(got.names.is_empty());
    assert!(
        got.truncated,
        "the cap was hit, so the list is not complete"
    );
}

#[test]
fn hidden_secret_folders_are_never_completed_and_never_listed_inside() {
    let f = fixture();
    let home = f.root.join("home");
    for sub in [".gnupg/private", ".config/gh", ".config/ok"] {
        fs::create_dir_all(home.join(sub)).unwrap();
    }
    let roots = roots_of(&f);
    let hidden = complete(&roots, &home, ".").names;
    assert!(!hidden.contains(&".ssh".to_owned()), "{hidden:?}");
    assert!(!hidden.contains(&".gnupg".to_owned()), "{hidden:?}");
    assert!(complete(&roots, &home.join(".gnupg"), "").names.is_empty());
    assert!(
        complete(&roots, &home.join(".config/gh"), "")
            .names
            .is_empty()
    );
}

#[test]
fn names_with_invisible_format_characters_are_dropped() {
    let f = fixture();
    let home = f.root.join("home");
    for name in [
        "evil\u{202e}gpj",
        "zero\u{200b}width",
        "bom\u{feff}",
        "fine",
    ] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    let got = listed(&f, &home, "");
    assert!(got.contains(&"fine".to_owned()), "{got:?}");
    assert!(
        got.iter()
            .all(|n| !n.contains(['\u{202e}', '\u{200b}', '\u{feff}'])),
        "{got:?}"
    );
}

// ---- the flight of a request (review round 2) -------------------------------

const SLOW: std::time::Duration = std::time::Duration::from_millis(300);
const BOUND: std::time::Duration = std::time::Duration::from_millis(30);

async fn free_soon(flight: &Flight) {
    for _ in 0..100 {
        if let Some(held) = flight.start() {
            drop(held);
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the flight was never freed");
}

fn quick_prober(f: &Fixture) -> (Prober, tokio::sync::mpsc::Receiver<Answer>) {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    let mut prober = Prober::new(f.env.clone(), tx);
    prober.bound = BOUND;
    (prober, rx)
}

fn slow_candidate(prober: &Prober, id: u64) {
    prober.many_with(
        crate::core::layout::PaneId::FIRST,
        id,
        vec![(Source::Recent, PathBuf::from("/h/slow"))],
        |_roots| {
            |_source, path: &Path| {
                std::thread::sleep(SLOW);
                Some(Ok(Probed {
                    path: path.to_path_buf(),
                    verdict: Verdict::Concrete,
                    drive: false,
                    main_repo: None,
                    project_root: None,
                    policy: None,
                }))
            }
        },
    );
}

#[tokio::test]
async fn a_slow_candidate_times_out_and_keeps_the_flight_until_its_thread_ends() {
    let f = fixture();
    let (prober, mut rx) = quick_prober(&f);
    slow_candidate(&prober, 1);
    let Some(Answer::Many(_, 1, found, busy)) = rx.recv().await else {
        panic!("expected the candidates");
    };
    assert!(!busy);
    assert!(found.iter().all(|(_, r)| r.is_err()), "{found:?}");
    // The thread still runs: a second request is turned away, not queued.
    assert!(prober.many.start().is_none());
    slow_candidate(&prober, 2);
    let Some(Answer::Many(_, 2, found, busy)) = rx.recv().await else {
        panic!("expected the candidates");
    };
    assert!(found.is_empty() && busy);
    free_soon(&prober.many).await;
}

#[tokio::test]
async fn a_slow_listing_times_out_and_a_second_one_is_busy_until_it_ends() {
    let f = fixture();
    let (prober, mut rx) = quick_prober(&f);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.completion_with(pane, 1, "a".into(), |_roots| {
        std::thread::sleep(SLOW);
        Completion {
            names: vec!["late".into()],
            ..Completion::default()
        }
    });
    let Some(Answer::Completed(_, 1, _, found)) = rx.recv().await else {
        panic!("expected the completions");
    };
    assert_eq!(found, Completion::default());
    prober.completion_with(pane, 2, "b".into(), |_roots| Completion::default());
    let Some(Answer::Completed(_, 2, _, found)) = rx.recv().await else {
        panic!("expected the completions");
    };
    assert!(found.busy && found.names.is_empty());
    free_soon(&prober.completions).await;
}

#[tokio::test]
async fn a_panicking_listing_frees_the_flight() {
    let f = fixture();
    let (prober, mut rx) = quick_prober(&f);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.completion_with(pane, 1, String::new(), |_roots| panic!("boom"));
    let Some(Answer::Completed(_, 1, _, found)) = rx.recv().await else {
        panic!("expected the completions");
    };
    assert_eq!(found, Completion::default());
    free_soon(&prober.completions).await;
}

#[tokio::test]
async fn a_panicking_candidate_frees_the_flight() {
    let f = fixture();
    let (prober, mut rx) = quick_prober(&f);
    prober.many_with(
        crate::core::layout::PaneId::FIRST,
        1,
        vec![(Source::Recent, PathBuf::from("/h/x"))],
        |_roots| |_source, _path: &Path| -> Option<Result<Probed, Refusal>> { panic!("boom") },
    );
    let Some(Answer::Many(_, 1, found, busy)) = rx.recv().await else {
        panic!("expected the candidates");
    };
    assert!(!busy && found.iter().all(|(_, r)| r.is_err()));
    free_soon(&prober.many).await;
}

// `/github` and the hint read the `origin` of the chat folder off the event
// loop, and the answer says which folder it was asked about.
#[tokio::test]
async fn a_prober_reads_the_origin_off_the_loop_and_names_the_folder() {
    use crate::core::ai::tools::github::GhRepo;
    let Some(git) = crate::runtime::tools::host::locate_git(std::ffi::OsStr::new("/usr/bin:/bin"))
    else {
        return;
    };
    let f = fixture();
    let project = f.root.join("home/project");
    let sh = |args: &[&str]| {
        let out = std::process::Command::new(&git)
            .args(args)
            .current_dir(&project)
            .env_clear()
            .env("HOME", f.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    sh(&["init", "-q", "."]);
    sh(&["remote", "add", "origin", "git@github.com:o/r.git"]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    prober.start_origin(pane, project.clone(), true);
    let Some(Answer::Origin(got_pane, folder, dialog, repo)) = rx.recv().await else {
        panic!("expected an origin answer");
    };
    assert_eq!((got_pane, folder.clone(), dialog), (pane, project, true));
    assert_eq!(repo.to_string(), "o/r");
    // Another folder, another answer: no repository, and `dialog` is carried.
    prober.start_origin(pane, f.root.join("srv/x"), false);
    let Some(Answer::Origin(_, folder, dialog, repo)) = rx.recv().await else {
        panic!("expected an origin answer");
    };
    assert_eq!((folder, dialog), (f.root.join("srv/x"), false));
    assert_eq!(repo, GhRepo::NoRepo);
}

// project-engine-policy: a linked worktree maps to its main repository, and
// anything unreadable maps to nothing (the folder's own rule then applies).
fn linked_worktree(root: &Path) -> (PathBuf, PathBuf) {
    let main = root.join("srv/acme");
    let tree = root.join("srv/acme-task-3-x");
    fs::create_dir_all(main.join(".git/worktrees/acme-task-3-x")).unwrap();
    fs::create_dir_all(tree.join("src")).unwrap();
    fs::write(
        main.join(".git/worktrees/acme-task-3-x/commondir"),
        "../..\n",
    )
    .unwrap();
    fs::write(
        main.join(".git/worktrees/acme-task-3-x/gitdir"),
        format!("{}\n", tree.join(".git").display()),
    )
    .unwrap();
    fs::write(
        tree.join(".git"),
        format!(
            "gitdir: {}\n",
            main.join(".git/worktrees/acme-task-3-x").display()
        ),
    )
    .unwrap();
    (main, tree)
}

#[test]
fn a_linked_worktree_maps_to_its_main_repository_from_any_depth() {
    let f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    assert_eq!(main_repo_of(&tree), Some(main.clone()));
    assert_eq!(main_repo_of(&tree.join("src")), Some(main));
}

#[test]
fn a_plain_repository_and_a_broken_link_map_to_nothing() {
    let f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    assert_eq!(main_repo_of(&main), None);
    assert_eq!(main_repo_of(&f.root.join("srv/x")), None);
    fs::write(tree.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    assert_eq!(main_repo_of(&tree), None);
    fs::write(tree.join(".git"), "garbage").unwrap();
    assert_eq!(main_repo_of(&tree), None);
    fs::remove_file(main.join(".git/worktrees/acme-task-3-x/commondir")).unwrap();
    fs::write(
        tree.join(".git"),
        format!(
            "gitdir: {}\n",
            main.join(".git/worktrees/acme-task-3-x").display()
        ),
    )
    .unwrap();
    assert_eq!(main_repo_of(&tree), None);
}

#[test]
fn the_probe_carries_the_main_repository_of_a_task_worktree() {
    let mut f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    f.env.home = Some(f.root.clone().into_os_string());
    let probed = probe(&f.env, &tree).unwrap();
    assert_eq!(probed.main_repo, Some(main));
}

// project-engine-policy, Menu row `This project`: the root an entry would name.
#[test]
fn the_probe_names_the_project_root_a_row_entry_would_use() {
    let mut f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    f.env.home = Some(f.root.clone().into_os_string());
    let plain = f.root.join("srv/plain");
    fs::create_dir_all(plain.join(".git")).unwrap();
    fs::create_dir_all(plain.join("src/deep")).unwrap();
    let real = |path: &Path| fs::canonicalize(path).unwrap();
    let root_of = |env: &_, path: &Path| probe(env, path).unwrap().project_root;
    assert_eq!(root_of(&f.env, &plain.join("src/deep")), Some(real(&plain)));
    assert_eq!(root_of(&f.env, &plain), Some(real(&plain)));
    // A linked worktree names its main repository, like its rule does.
    assert_eq!(root_of(&f.env, &tree.join("src")), Some(main));
    // Outside git: no project.
    assert_eq!(root_of(&f.env, &f.root.join("srv")), None);
}

// Review W3: a `.git` above HOME must not make HOME's ancestors the project.
#[test]
fn a_repository_above_home_is_not_a_project() {
    let mut f = fixture();
    let home = f.root.join("srv/h");
    fs::create_dir_all(home.join("work")).unwrap();
    f.env.home = Some(home.clone().into_os_string());
    fs::create_dir_all(f.root.join(".git")).unwrap();
    assert_eq!(
        probe(&f.env, &home.join("work")).unwrap().project_root,
        None
    );
    // A repository beside HOME is still a project.
    let beside = f.root.join("srv/other");
    fs::create_dir_all(beside.join(".git")).unwrap();
    let real = fs::canonicalize(&beside).unwrap();
    assert_eq!(probe(&f.env, &beside).unwrap().project_root, Some(real));
}

#[test]
fn a_repository_at_home_is_not_a_project() {
    let mut f = fixture();
    f.env.home = Some(f.root.clone().into_os_string());
    fs::create_dir_all(f.root.join(".git")).unwrap();
    assert_eq!(
        probe(&f.env, &f.root.join("srv")).unwrap().project_root,
        None
    );
}

// Review W3: the common dir is the main repository's `.git`, or, for a bare
// repository or a separate git dir, the common dir itself.
#[test]
fn a_worktree_of_a_bare_repository_maps_to_the_common_dir_itself() {
    let f = fixture();
    let bare = f.root.join("srv/acme.git");
    let tree = f.root.join("srv/acme-wt");
    fs::create_dir_all(bare.join("worktrees/wt")).unwrap();
    fs::create_dir_all(&tree).unwrap();
    fs::write(bare.join("worktrees/wt/commondir"), "../..\n").unwrap();
    fs::write(
        bare.join("worktrees/wt/gitdir"),
        format!("{}\n", tree.join(".git").display()),
    )
    .unwrap();
    fs::write(
        tree.join(".git"),
        format!("gitdir: {}\n", bare.join("worktrees/wt").display()),
    )
    .unwrap();
    assert_eq!(main_repo_of(&tree), Some(bare));
}

#[test]
fn a_relative_gitdir_is_read_against_the_worktree() {
    let f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    fs::write(
        tree.join(".git"),
        "gitdir: ../acme/.git/worktrees/acme-task-3-x\n",
    )
    .unwrap();
    assert_eq!(main_repo_of(&tree), Some(main));
}

#[test]
fn an_oversized_or_non_utf8_git_file_maps_to_nothing() {
    let f = fixture();
    let (main, tree) = linked_worktree(&f.root);
    let gitdir = main.join(".git/worktrees/acme-task-3-x");
    let long = format!("gitdir: {}\n{}", gitdir.display(), "x".repeat(5000));
    fs::write(tree.join(".git"), long).unwrap();
    assert_eq!(main_repo_of(&tree), None);
    let mut bytes = format!("gitdir: {}\n", gitdir.display()).into_bytes();
    bytes.push(0xff);
    fs::write(tree.join(".git"), bytes).unwrap();
    assert_eq!(main_repo_of(&tree), None);
}

// A forged link: a `.git` file and a fake git folder built inside a checkout
// must not make it inherit another repository's rule.
fn forged_checkout(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let victim = root.join("srv/victim");
    let tree = root.join("srv/forged");
    let fake = tree.join("fake-gitdir");
    fs::create_dir_all(victim.join(".git/worktrees")).unwrap();
    fs::create_dir_all(&fake).unwrap();
    fs::write(
        fake.join("commondir"),
        format!("{}\n", victim.join(".git").display()),
    )
    .unwrap();
    fs::write(tree.join(".git"), format!("gitdir: {}\n", fake.display())).unwrap();
    (victim, tree, fake)
}

#[test]
fn a_forged_link_without_a_backlink_maps_to_nothing() {
    let f = fixture();
    let (_, tree, _) = forged_checkout(&f.root);
    assert_eq!(main_repo_of(&tree), None);
}

#[test]
fn a_forged_link_with_a_wrong_backlink_maps_to_nothing() {
    let f = fixture();
    let (victim, tree, fake) = forged_checkout(&f.root);
    fs::write(
        fake.join("gitdir"),
        format!("{}\n", victim.join(".git").display()),
    )
    .unwrap();
    assert_eq!(main_repo_of(&tree), None);
}

#[test]
fn a_gitdir_outside_the_common_worktrees_folder_maps_to_nothing() {
    let f = fixture();
    let (_, tree, fake) = forged_checkout(&f.root);
    // The backlink is right, but the gitdir is not `<common>/worktrees/<name>`.
    fs::write(
        fake.join("gitdir"),
        format!("{}\n", tree.join(".git").display()),
    )
    .unwrap();
    assert_eq!(main_repo_of(&tree), None);
}

#[test]
fn a_worktree_made_by_git_maps_to_its_main_repository() {
    let f = fixture();
    let main = f.root.join("srv/real");
    let tree = f.root.join("srv/real-wt");
    fs::create_dir_all(&main).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(
        &main,
        &["worktree", "add", "-q", tree.to_str().unwrap(), "-b", "wt"],
    );
    assert_eq!(main_repo_of(&tree), Some(main));
}

// Review S1: the real probe fills `Probed::policy`.
#[test]
fn the_probe_reads_the_repository_file_of_the_folder() {
    let f = fixture();
    let project = f.root.join("home/project");
    assert_eq!(probe(&f.env, &project).unwrap().policy, None);
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir_all(project.join(".lzr")).unwrap();
    let file = project.join(".lzr/policy.toml");
    fs::write(&file, "[ai]\nlocal_only = true\n").unwrap();
    let got = probe(&f.env, &project.join("src")).unwrap();
    assert_eq!(got.policy, Some(RepoPolicy::local(file)));
}

// Review W3: a linked worktree without the file honors its main repository's.
#[test]
fn a_linked_worktree_takes_the_file_of_its_main_repository() {
    let f = fixture();
    let (main, tree) = linked_worktree(&f.root.join("home"));
    assert_eq!(probe(&f.env, &tree).unwrap().policy, None);
    fs::create_dir_all(main.join(".lzr")).unwrap();
    let file = main.join(".lzr/policy.toml");
    fs::write(&file, "[ai]\nlocal_only = true\n").unwrap();
    let got = probe(&f.env, &tree.join("src")).unwrap();
    assert_eq!(got.policy, Some(RepoPolicy::local(file)));
    // Its own file is nearer and is the one named.
    fs::create_dir_all(tree.join(".lzr")).unwrap();
    let own = tree.join(".lzr/policy.toml");
    fs::write(&own, "[ai]\nlocal_only = true\n").unwrap();
    assert_eq!(
        probe(&f.env, &tree).unwrap().policy,
        Some(RepoPolicy::local(own))
    );
}

// #1085, 7: a chat whose folder had no repository looks again before a send.
// The look is the one the notes use, answers once, and never blocks.
#[tokio::test]
async fn a_prober_says_whether_a_folder_is_in_a_repository_now() {
    let f = git_fixture();
    let home = f.root.join("home");
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let pane = crate::core::layout::PaneId::FIRST;
    for (sub, expected) in [
        ("project/src", Some(true)),
        ("plain/x", Some(false)),
        ("gone", Some(false)),
    ] {
        let cwd = home.join(sub);
        prober.start_repo(pane, cwd.clone());
        let Some(Answer::Repo(got, folder, found)) = rx.recv().await else {
            panic!("expected a repo answer");
        };
        assert_eq!((got, folder, found), (pane, cwd, expected), "{sub}");
    }
}

#[tokio::test]
async fn a_look_that_finds_the_disk_busy_answers_false_at_once() {
    let f = git_fixture();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let prober = Prober::new(f.env.clone(), tx);
    let _stuck = RepoHeld::take(&prober.repo, crate::core::layout::PaneId::FIRST).expect("free");
    let cwd = f.root.join("home/project/src");
    prober.start_repo(crate::core::layout::PaneId::FIRST, cwd.clone());
    let Some(Answer::Repo(_, folder, found)) = rx.recv().await else {
        panic!("expected a repo answer");
    };
    assert_eq!((folder, found), (cwd, None));
}

#[tokio::test]
async fn looks_of_two_panes_both_answer_and_one_pane_is_never_looked_at_twice() {
    use crate::core::layout::PaneId;
    let f = git_fixture();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let prober = Prober::new(f.env.clone(), tx);
    let cwd = f.root.join("home/project/src");
    let (one, two) = (PaneId::FIRST, PaneId::for_test(2));
    prober.start_repo(one, cwd.clone());
    prober.start_repo(two, cwd.clone());
    let mut got = Vec::new();
    for _ in 0..2 {
        let Some(Answer::Repo(pane, _, found)) = rx.recv().await else {
            panic!("expected a repo answer");
        };
        got.push((pane, found));
    }
    got.sort();
    assert_eq!(got, [(one, Some(true)), (two, Some(true))]);
    // The same pane twice while its first look is on the disk: one is busy.
    let _held = RepoHeld::take(&prober.repo, one).expect("free");
    prober.start_repo(one, cwd);
    let Some(Answer::Repo(_, _, found)) = rx.recv().await else {
        panic!("expected a repo answer");
    };
    assert_eq!(found, None);
}

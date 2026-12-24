//! The file a question names is the file that is read, or nothing is read.
//! Spec (agent-tools, What a read question names).

use std::{os::unix::fs::symlink, sync::Mutex};

use super::{exec_tests::*, *};
use crate::core::ai::{
    chat::approval::{ApprovalAsk, Reach},
    tools::registry::{Family, FamilySet},
};

const MOVED: &str = "the path leads elsewhere than the question named: nothing was read; ask again";
const BOTH: [Locality; 2] = [Locality::Local, Locality::Cloud];

type Change = Box<dyn FnOnce() + Send>;

/// Says yes, after doing `change` as if the disk changed while the question
/// was open.
struct Answers {
    change: Mutex<Option<Change>>,
    asked: Mutex<Vec<ApprovalAsk>>,
}

impl Answers {
    fn yes() -> Arc<Self> {
        Self::after(|| ())
    }

    fn after(change: impl FnOnce() + Send + 'static) -> Arc<Self> {
        Arc::new(Self {
            change: Mutex::new(Some(Box::new(change))),
            asked: Mutex::default(),
        })
    }

    /// The path and the reach of each read question.
    fn named(&self) -> Vec<(String, Reach)> {
        (self.asked.lock().unwrap().iter())
            .filter_map(|ask| match ask {
                ApprovalAsk::Read { path, reach, .. } => Some((path.clone(), *reach)),
                _ => None,
            })
            .collect()
    }

    fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

impl Approver for Answers {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        if let Some(change) = self.change.lock().unwrap().take() {
            change();
        }
        async { Decision::Sent.into() }.boxed()
    }
}

/// `home/proj` with a `docs/notes.txt`, and `home/private` outside it.
fn world() -> World {
    let w = world_with(|exec| exec);
    std::fs::create_dir_all(w.proj.join("docs")).unwrap();
    std::fs::create_dir_all(w.home.join("private/sub")).unwrap();
    std::fs::write(w.proj.join("docs/notes.txt"), "PROJECT notes\n").unwrap();
    std::fs::write(w.home.join("private/notes.txt"), "PRIVATE notes\n").unwrap();
    std::fs::write(w.home.join("private/sub/a.txt"), "PRIVATE a\n").unwrap();
    w
}

/// A turn of a chat of `origin`, as one that reads, searches and writes.
fn turn(
    w: &World,
    origin: &Path,
    locality: Locality,
    approver: Arc<Answers>,
) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
    let (tx, rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, locality, origin.to_path_buf());
    scope.approver = approver;
    scope.families = FamilySet::LEGACY.with(Family::Write).with(Family::Search);
    scope.stage_key = Some(key());
    (w.host.dispatch(scope), rx)
}

fn read(path: &str) -> Call {
    Call::ReadFile {
        path: path.into(),
        lines: None,
    }
}

/// The text of one read of `path`, with the answers it got.
async fn reads(
    w: &World,
    origin: &Path,
    locality: Locality,
    path: &str,
    approver: &Arc<Answers>,
) -> String {
    let (d, _rx) = turn(w, origin, locality, approver.clone());
    d.call(read(path)).await.text
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

fn retarget(link: &Path, target: &Path) {
    std::fs::remove_file(link).unwrap();
    symlink(target, link).unwrap();
}

#[tokio::test]
async fn dot_dot_after_a_link_names_the_file_it_reaches() {
    for locality in BOTH {
        let w = world();
        symlink(w.home.join("private/sub"), w.proj.join("docs/link")).unwrap();
        let asks = Answers::yes();
        let text = reads(&w, &w.proj, locality, "docs/link/../notes.txt", &asks).await;
        let real = shown(&w.home.join("private/notes.txt"));
        assert_eq!(asks.named(), [(real, Reach::Other)], "{locality:?}");
        assert!(text.contains("PRIVATE notes"), "{locality:?}: {text}");
    }
}

#[tokio::test]
async fn a_link_that_leads_outside_is_named_by_its_target() {
    for locality in BOTH {
        let w = world();
        symlink(w.home.join("private/notes.txt"), w.proj.join("docs/out")).unwrap();
        let asks = Answers::yes();
        reads(&w, &w.proj, locality, "docs/out", &asks).await;
        let real = shown(&w.home.join("private/notes.txt"));
        assert_eq!(asks.named(), [(real, Reach::Other)], "{locality:?}");
    }
}

#[tokio::test]
async fn a_link_retargeted_while_the_question_is_open_reads_nothing() {
    for locality in BOTH {
        let w = world();
        let link = w.proj.join("docs/out");
        symlink(w.home.join("private/notes.txt"), &link).unwrap();
        let other = w.home.join("private/sub/a.txt");
        let asks = Answers::after(move || retarget(&link, &other));
        let text = reads(&w, &w.proj, locality, "docs/out", &asks).await;
        assert_eq!(text, MOVED, "{locality:?}");
    }
}

// The question said the file is inside the project.
#[tokio::test]
async fn a_read_asked_as_inside_the_root_never_sends_an_outside_file() {
    let w = world();
    let link = w.proj.join("docs/in");
    symlink(w.proj.join("docs/notes.txt"), &link).unwrap();
    let other = w.home.join("private/notes.txt");
    let asks = Answers::after(move || retarget(&link, &other));
    let text = reads(&w, &w.proj, Locality::Cloud, "docs/in", &asks).await;
    let named = shown(&w.proj.join("docs/notes.txt"));
    assert_eq!(asks.named(), [(named, Reach::Root)]);
    assert_eq!(text, MOVED);
}

#[tokio::test]
async fn a_link_inside_the_root_still_reads() {
    for locality in BOTH {
        let w = world();
        symlink(w.proj.join("docs/notes.txt"), w.proj.join("docs/in")).unwrap();
        let asks = Answers::yes();
        let text = reads(&w, &w.proj, locality, "docs/in", &asks).await;
        assert!(text.contains("PROJECT notes"), "{locality:?}: {text}");
        assert_eq!(asks.count(), usize::from(locality == Locality::Cloud));
    }
}

// The chat folder spelled through a link (a home behind one, macOS `/tmp`).
#[tokio::test]
async fn a_root_behind_a_link_reads_and_is_asked_no_more_than_before() {
    for locality in BOTH {
        let w = world();
        let alias = w.home.join("alias");
        symlink(&w.proj, &alias).unwrap();
        let asks = Answers::yes();
        let text = reads(&w, &alias, locality, "docs/notes.txt", &asks).await;
        assert!(text.contains("PROJECT notes"), "{locality:?}: {text}");
        assert_eq!(asks.count(), usize::from(locality == Locality::Cloud));
    }
    // A read the user allowed covers the edit of the same file, as before.
    let w = world();
    let alias = w.home.join("alias");
    symlink(&w.proj, &alias).unwrap();
    let asks = Answers::yes();
    let (d, _rx) = turn(&w, &alias, Locality::Cloud, asks.clone());
    d.call(read("docs/notes.txt")).await;
    let edit = d
        .call(Call::EditFile {
            path: "docs/notes.txt".into(),
            old: "PROJECT".into(),
            new: "THE".into(),
        })
        .await;
    assert!(!edit.is_error, "{edit:?}");
    assert_eq!(asks.count(), 1, "{:?}", asks.named());
}

#[tokio::test]
async fn a_missing_file_is_refused_as_before() {
    for locality in BOTH {
        let w = world();
        let asks = Answers::yes();
        let text = reads(&w, &w.proj, locality, "docs/nope.txt", &asks).await;
        assert_eq!(text, "path not available", "{locality:?}");
    }
}

// A local read inside the root asks nothing: it stays there, whatever the
// link does between the check and the open.
#[tokio::test]
async fn an_unasked_local_read_cannot_be_led_outside_the_root() {
    let w = world();
    let link = w.proj.join("docs/in");
    symlink(w.proj.join("docs/notes.txt"), &link).unwrap();
    let other = w.home.join("private/notes.txt");
    crate::runtime::tools::fs::hooks::before_read(&w.proj, move || retarget(&link, &other));
    let asks = Answers::yes();
    let text = reads(&w, &w.proj, Locality::Local, "docs/in", &asks).await;
    assert_eq!(asks.count(), 0);
    assert_eq!(text, "path not available");
}

#[tokio::test]
async fn an_edit_question_names_the_real_file_and_stages_no_other() {
    let w = world();
    let link = w.proj.join("docs/in");
    symlink(w.proj.join("docs/notes.txt"), &link).unwrap();
    let plain = link.clone();
    // The link becomes a plain file while the question is open.
    let asks = Answers::after(move || {
        std::fs::remove_file(&plain).unwrap();
        std::fs::write(&plain, "PROJECT other\n").unwrap();
    });
    let (d, _rx) = turn(&w, &w.proj, Locality::Cloud, asks.clone());
    let out = d
        .call(Call::EditFile {
            path: "docs/in".into(),
            old: "PROJECT".into(),
            new: "THE".into(),
        })
        .await;
    let named = shown(&w.proj.join("docs/notes.txt"));
    assert_eq!(asks.named(), [(named, Reach::Other)]);
    assert_eq!(out.text, MOVED);
}

#[tokio::test]
async fn a_search_whose_root_is_replaced_while_asked_searches_nothing() {
    let w = world();
    let (proj, moved, other) = (w.proj.clone(), w.home.join("moved"), w.home.join("private"));
    let asks = Answers::after(move || {
        std::fs::rename(&proj, &moved).unwrap();
        symlink(&other, &proj).unwrap();
    });
    let (d, _rx) = turn(&w, &w.proj, Locality::Cloud, asks.clone());
    let out = d
        .call(Call::Grep {
            pattern: "notes".into(),
            dir: None,
        })
        .await;
    assert_eq!(asks.count(), 1);
    assert_eq!(out.text, MOVED);
}

#[tokio::test]
async fn a_missing_file_that_becomes_a_link_while_asked_reads_nothing() {
    let w = world();
    let (path, other) = (
        w.proj.join("docs/new.txt"),
        w.home.join("private/notes.txt"),
    );
    let asks = Answers::after(move || symlink(&other, &path).unwrap());
    let text = reads(&w, &w.proj, Locality::Cloud, "docs/new.txt", &asks).await;
    assert_eq!(text, MOVED);
}

// The target's name would not show as it is: no question can name it.
#[tokio::test]
async fn a_link_to_a_name_that_cannot_be_shown_is_not_asked_by_its_own() {
    let w = world();
    let target = w.home.join("private/a\u{200b}b.txt");
    std::fs::write(&target, "PRIVATE hidden\n").unwrap();
    symlink(&target, w.proj.join("docs/odd")).unwrap();
    let asks = Answers::yes();
    let text = reads(&w, &w.proj, Locality::Cloud, "docs/odd", &asks).await;
    assert_eq!(asks.count(), 0);
    assert_eq!(text, "path cannot be shown safely");
}

/// Stages `text` for `path` in the batch of the chat of `d`.
async fn stages(d: &Arc<dyn Dispatch>, path: &str, text: &str) {
    let out = d
        .call(Call::WriteFile {
            path: path.into(),
            content: text.into(),
        })
        .await;
    assert!(!out.is_error, "{path}: {out:?}");
}

// The path asked about becomes a link to a staged file after it was checked
// and before the staged text is looked up: that file was not named.
#[tokio::test]
async fn a_link_put_there_before_the_staged_lookup_gives_no_other_staged_text() {
    let w = world();
    std::fs::write(w.proj.join("docs/other.txt"), "PROJECT other\n").unwrap();
    let link = w.proj.join("docs/in");
    symlink(w.proj.join("docs/notes.txt"), &link).unwrap();
    let (d, _rx) = turn(&w, &w.proj, Locality::Cloud, Answers::yes());
    stages(&d, "docs/other.txt", "STAGED other\n").await;
    let other = w.proj.join("docs/other.txt");
    crate::runtime::tools::fs::hooks::before_read(&w.proj, move || retarget(&link, &other));
    let out = d.call(read("docs/in")).await;
    assert_eq!(out.text, MOVED);
}

// Spec (What a read question names): the staged text of the file named is
// read, whether or not the file is on disk, also in folders only the batch
// makes, paged, and from a chat folder behind a link.
#[tokio::test]
async fn the_staged_text_of_the_named_file_is_read() {
    for locality in BOTH {
        let w = world();
        let alias = w.home.join("alias");
        symlink(&w.proj, &alias).unwrap();
        let (d, _rx) = turn(&w, &alias, locality, Answers::yes());
        stages(&d, "docs/notes.txt", "STAGED notes\n").await;
        for dir in ["new", "new/deep"] {
            let out = d.call(Call::CreateDir { path: dir.into() }).await;
            assert!(!out.is_error, "{dir}: {out:?}");
        }
        stages(&d, "new/deep/a.txt", "one\ntwo\nthree\n").await;
        let out = d.call(read("new/deep/a.txt")).await;
        assert!(
            out.text.contains("one\ntwo\nthree"),
            "{locality:?}: {out:?}"
        );
        let page = d
            .call(Call::ReadFile {
                path: "new/deep/a.txt".into(),
                lines: Some(crate::core::ai::tools::Lines { start: 2, max: 1 }),
            })
            .await;
        assert!(
            page.text.contains("two") && !page.text.contains("three"),
            "{locality:?}: {page:?}"
        );
        // Deleted on disk, still staged.
        std::fs::remove_file(w.proj.join("docs/notes.txt")).unwrap();
        let out = d.call(read("docs/notes.txt")).await;
        assert!(out.text.contains("STAGED notes"), "{locality:?}: {out:?}");
    }
}

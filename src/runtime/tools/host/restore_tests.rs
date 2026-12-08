//! Tool arguments that came back with placeholders (chat-guardrails I3): the
//! host restores them before the call runs, a call that can reach the network
//! asks every time, and a write never puts `[REDACTED]` into a file.

#![cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(dead_code, unused_imports)
)]

use super::{
    tests::{Scripted, events},
    *,
};
use crate::core::ai::{
    guard::{SessionGuard, open},
    memory::local::pii::PiiKind,
    tools::{
        registry::{Family, FamilySet},
        stage::StageKey,
    },
};
use crate::core::layout::PaneId;

const MAIL: &str = "ana@example.com";

pub(super) fn filled() -> SessionGuard {
    let guard = SessionGuard::default();
    open(&guard).placeholder(PiiKind::Email, MAIL);
    guard
}

struct World {
    _dir: tempfile::TempDir,
    proj: PathBuf,
    host: Arc<ToolHost>,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let proj = home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let host = ToolHost::new(Some(home.into()), None, None, Limits::default());
    World {
        _dir: dir,
        proj,
        host,
    }
}

impl World {
    fn turn(
        &self,
        approver: Arc<dyn Approver>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        self.turn_on(Locality::Cloud, approver)
    }

    fn local_turn(
        &self,
        approver: Arc<dyn Approver>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        self.turn_on(Locality::Local, approver)
    }

    fn turn_on(
        &self,
        locality: Locality,
        approver: Arc<dyn Approver>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        self.turn_with(locality, approver, filled())
    }

    fn turn_with(
        &self,
        locality: Locality,
        approver: Arc<dyn Approver>,
        guard: SessionGuard,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        let (tx, rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, locality, self.proj.clone());
        scope.approver = approver;
        scope.families = FamilySet::LEGACY.with(Family::Write);
        scope.stage_key = Some(StageKey::Pane(PaneId::for_test(1)));
        scope.guard = guard;
        (self.host.dispatch(scope), rx)
    }
}

fn restored_of(seen: &[StreamEvent]) -> Vec<Vec<String>> {
    seen.iter()
        .filter_map(|event| match event {
            StreamEvent::ToolCall { restored, .. } => Some(restored.clone()),
            _ => None,
        })
        .collect()
}

fn edit(path: &str, old: &str, new: &str) -> Call {
    Call::EditFile {
        path: path.into(),
        old: old.into(),
        new: new.into(),
    }
}

// Spec (chat-guardrails, tool arguments): a write that carries a placeholder
// stages the real value, and it needs no extra approval: no network tool.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn an_edit_with_a_placeholder_matches_the_real_value_and_asks_nothing_more() {
    let w = world();
    std::fs::write(w.proj.join("mail.txt"), format!("to: {MAIL}\n")).unwrap();
    let approver = Scripted::new(Decision::Sent);
    let (dispatch, mut rx) = w.turn(approver.clone());
    let out = dispatch
        .call(edit("mail.txt", "to: [EMAIL_1]", "cc: [EMAIL_1]"))
        .await;
    assert!(!out.is_error, "{out:?}");
    // A cloud edit asks as ever; the placeholder adds no second ask.
    assert_eq!(approver.asked.lock().unwrap().len(), 1);
    let seen = events(&mut rx);
    // Told only for a call that can reach the network.
    assert_eq!(restored_of(&seen), [Vec::<String>::new()]);
}

// Spec (chat-guardrails, forced approval): restored data on its way to a
// network tool asks, with the real value shown, and an answer that is not the
// user's `y` is not taken.
#[tokio::test]
async fn a_command_in_a_pane_with_restored_data_asks_and_shows_the_real_value() {
    let w = world();
    let approver = Scripted::new(Decision::Denied("no"));
    let (dispatch, mut rx) = w.turn(approver.clone());
    let out = dispatch
        .call(Call::RunInPane {
            command: "mail [EMAIL_1]".into(),
        })
        .await;
    assert!(out.is_error);
    assert_eq!(
        *approver.asked.lock().unwrap(),
        [ApprovalAsk::Run {
            command: format!("mail {MAIL}")
        }]
    );
    assert_eq!(restored_of(&events(&mut rx)), [["[EMAIL_1]"]]);
}

fn write(path: &str, content: &str) -> Call {
    Call::WriteFile {
        path: path.into(),
        content: content.into(),
    }
}

// W3: two spellings of one address are two placeholders, so a file that holds
// both keeps both when the model rewrites it with placeholders.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_rewrite_of_a_file_with_two_spellings_keeps_both() {
    let w = world();
    let guard = SessionGuard::default();
    open(&guard).placeholder(PiiKind::Email, MAIL);
    open(&guard).placeholder(PiiKind::Email, "Ana@Example.com");
    let (dispatch, mut rx) = w.turn_with(Locality::Cloud, Scripted::new(Decision::Sent), guard);
    dispatch
        .call(write("mail.txt", "[EMAIL_1] and [EMAIL_2]\n"))
        .await;
    events(&mut rx);
    let out = dispatch.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(
        std::fs::read_to_string(w.proj.join("mail.txt")).unwrap(),
        format!("{MAIL} and Ana@Example.com\n")
    );
}

// W2: a local turn in a pane whose vault holds entries (an engine switch) is
// byte-identical: the model's literal `[EMAIL_1]` stays in the file.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_local_turn_writes_the_literal_placeholder_even_with_a_full_vault() {
    let w = world();
    let (dispatch, mut rx) = w.local_turn(Scripted::new(Decision::Sent));
    dispatch.call(write("doc.md", "mail [EMAIL_1]\n")).await;
    events(&mut rx);
    let out = dispatch.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(
        std::fs::read_to_string(w.proj.join("doc.md")).unwrap(),
        "mail [EMAIL_1]\n"
    );
}

// A local network call is not restored either: nothing to tell or to ask.
#[tokio::test]
async fn a_local_command_keeps_the_literal_placeholder_and_restores_nothing() {
    let w = world();
    let approver = Scripted::new(Decision::Denied("no"));
    let (dispatch, mut rx) = w.local_turn(approver.clone());
    dispatch
        .call(Call::RunInPane {
            command: "mail [EMAIL_1]".into(),
        })
        .await;
    assert_eq!(
        *approver.asked.lock().unwrap(),
        [ApprovalAsk::Run {
            command: "mail [EMAIL_1]".into()
        }]
    );
    assert_eq!(restored_of(&events(&mut rx)), [Vec::<String>::new()]);
}

fn note(text: &str) -> Call {
    use crate::core::ai::{memory::kind::MemKind, tools::memory_note::MemoryNote};
    Call::MemoryNote(MemoryNote {
        kind: MemKind::Bugfix,
        area: "backend".into(),
        text: text.into(),
        refs: Vec::new(),
    })
}

fn noting(w: &World, locality: Locality, approver: Arc<Scripted>) -> Arc<dyn Dispatch> {
    let (tx, rx) = mpsc::channel(32);
    // Nobody reads the events here: keep the receiver open and ignore them.
    std::mem::forget(rx);
    let mut scope = TurnScope::new(tx, locality, w.proj.clone());
    scope.approver = approver;
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    scope.guard = filled();
    w.host.dispatch(scope)
}

// W1: a note outlives the conversation, so a placeholder in it means nothing
// later: refused with a tool error and a notice, never asked, never saved.
#[tokio::test]
async fn a_note_with_a_known_placeholder_is_refused_with_an_error_and_a_notice() {
    let w = world();
    let approver = Scripted::new(Decision::Sent);
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Cloud, w.proj.clone());
    scope.approver = approver.clone();
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    scope.guard = filled();
    let out = w
        .host
        .dispatch(scope)
        .call(note("mail [EMAIL_1] about it"))
        .await;
    let why = "memory note refused: it holds a personal data placeholder ([EMAIL_1]) that \
               means nothing in another conversation; write the note without personal data";
    assert!(out.is_error, "{out:?}");
    assert_eq!(out.text, why);
    assert!(approver.asked.lock().unwrap().is_empty());
    let seen = events(&mut rx);
    assert!(
        seen.iter()
            .any(|e| matches!(e, StreamEvent::Notice(n) if n == why)),
        "{seen:?}"
    );
}

// An unknown placeholder or none at all is the model's own text: the note
// goes to the app as ever. A local turn was never masked: same.
#[tokio::test]
async fn a_note_without_a_known_placeholder_or_on_a_local_turn_goes_to_the_app() {
    let w = world();
    for (locality, text) in [
        (Locality::Cloud, "plain fix"),
        (Locality::Cloud, "mail [EMAIL_9]"),
        (Locality::Local, "mail [EMAIL_1]"),
    ] {
        let approver = Scripted::new(Decision::Sent);
        noting(&w, locality, approver.clone())
            .call(note(text))
            .await;
        assert!(
            matches!(approver.asked.lock().unwrap().as_slice(), [ApprovalAsk::MemoryNote(n)] if n.text == text),
            "{text}"
        );
    }
}

// A call without a placeholder is untouched: no restored names.
#[tokio::test]
async fn a_call_without_a_placeholder_reports_nothing_restored() {
    let w = world();
    let (dispatch, mut rx) = w.turn(Scripted::new(Decision::Denied("no")));
    dispatch
        .call(Call::RunInPane {
            command: "echo [EMAIL_9]".into(),
        })
        .await;
    assert_eq!(restored_of(&events(&mut rx)), [Vec::<String>::new()]);
}

// A turn whose vault is empty (every turn until personal data is masked)
// runs exactly as before.
#[tokio::test]
async fn an_empty_vault_changes_nothing() {
    let w = world();
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = Scripted::new(Decision::Denied("no"));
    scope.guard = SessionGuard::default();
    assert!(open(&scope.guard).is_empty());
    let call = Call::RunInPane {
        command: "mail [EMAIL_1]".into(),
    };
    w.host.dispatch(scope).call(call).await;
    assert_eq!(restored_of(&events(&mut rx)), [Vec::<String>::new()]);
}

// Spec (chat-guardrails, `[REDACTED]` write guard): on a cloud turn the model
// learned the marker from masked input; writing it would destroy the real
// value. The count of the marker may not grow, in a new or an existing file.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_cloud_write_that_adds_the_redacted_marker_is_refused_with_a_notice() {
    let w = world();
    std::fs::write(w.proj.join("plain.txt"), "key = 1\n").unwrap();
    std::fs::write(w.proj.join("marked.txt"), "key = [REDACTED]\n").unwrap();
    let (dispatch, mut rx) = w.turn_on(Locality::Cloud, Scripted::new(Decision::Sent));
    let write = |path: &str, content: &str| Call::WriteFile {
        path: path.into(),
        content: content.into(),
    };
    for refused in [
        write("new.txt", "key = [REDACTED]\n"),
        write("plain.txt", "key = [REDACTED]\n"),
        edit("plain.txt", "key = 1", "key = [REDACTED]"),
        // The file holds the marker elsewhere: one more is still one more.
        write("marked.txt", "key = [REDACTED]\nmore = [REDACTED]\n"),
        edit(
            "marked.txt",
            "key = [REDACTED]",
            "key = [REDACTED] [REDACTED]",
        ),
    ] {
        let out = dispatch.call(refused.clone()).await;
        assert!(out.is_error, "{refused:?}: {out:?}");
        let seen = events(&mut rx);
        assert!(
            seen.iter().any(|e| matches!(e, StreamEvent::Notice(n)
                if n.contains("[REDACTED]") && n.contains("write refused"))),
            "{seen:?}"
        );
    }
    for allowed in [
        write("marked.txt", "key = [REDACTED]\nmore = 2\n"),
        edit("marked.txt", "key = [REDACTED]", "key = [REDACTED] # kept"),
        write("other.txt", "no marker\n"),
    ] {
        let out = dispatch.call(allowed.clone()).await;
        assert!(!out.is_error, "{allowed:?}: {out:?}");
    }
}

// A local engine is never masked: the literal is the user's own text.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_local_write_of_the_redacted_literal_is_allowed() {
    let w = world();
    let (dispatch, mut rx) = w.local_turn(Scripted::new(Decision::Denied("no")));
    let out = dispatch
        .call(Call::WriteFile {
            path: "doc.md".into(),
            content: "masks as [REDACTED]\n".into(),
        })
        .await;
    assert!(!out.is_error, "{out:?}");
    let seen = events(&mut rx);
    assert!(
        !seen.iter().any(|e| matches!(e, StreamEvent::Notice(_))),
        "{seen:?}"
    );
}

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
        self.turn_on(Locality::Local, approver)
    }

    fn turn_on(
        &self,
        locality: Locality,
        approver: Arc<dyn Approver>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        let (tx, rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, locality, self.proj.clone());
        scope.approver = approver;
        scope.families = FamilySet::LEGACY.with(Family::Write);
        scope.stage_key = Some(StageKey::Pane(PaneId::for_test(1)));
        scope.guard = filled();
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
    let approver = Scripted::new(Decision::Denied("no"));
    let (dispatch, mut rx) = w.turn(approver.clone());
    let out = dispatch
        .call(edit("mail.txt", "to: [EMAIL_1]", "cc: [EMAIL_1]"))
        .await;
    assert!(!out.is_error, "{out:?}");
    assert!(approver.asked.lock().unwrap().is_empty());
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
    let (dispatch, mut rx) = w.turn(Scripted::new(Decision::Denied("no")));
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

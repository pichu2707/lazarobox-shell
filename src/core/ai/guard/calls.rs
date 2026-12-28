//! The text of a tool call the model wrote, with the placeholders the vault
//! knows put back before the call runs, and which calls can carry it off the
//! machine.

use super::{Vault, restore_text};
use crate::core::ai::tools::Call;

/// `call` with every placeholder in its model-written text replaced by the
/// real value, and the placeholders replaced. An empty vault changes nothing.
pub fn restore(call: Call, vault: &Vault) -> (Call, Vec<String>) {
    let mut names = Vec::new();
    if vault.is_empty() {
        return (call, names);
    }
    let call = call.map_text(&mut |text| restore_text(vault, &text, &mut names));
    (call, names)
}

/// The first placeholder the vault knows that a `memory_note` holds. A note
/// outlives the conversation, so a placeholder in it would mean nothing later.
pub fn note_placeholder(call: &Call, vault: &Vault) -> Option<String> {
    let Call::MemoryNote(note) = call else {
        return None;
    };
    let mut names = Vec::new();
    for text in [&note.text, &note.area].into_iter().chain(&note.refs) {
        restore_text(vault, text, &mut names);
    }
    names.into_iter().next()
}

/// Whether the call can send what it carries off this machine. Every call is
/// named, with no catch-all arm, so a new tool forces a decision here.
pub fn reaches_network(call: &Call) -> bool {
    match call {
        // `RunCommand` is here whatever the sandbox does: it may allow the
        // network, and approval every time is accepted.
        Call::RunInPane { .. }
        | Call::RunCommand { .. }
        | Call::RunShell { .. }
        | Call::External { .. }
        | Call::GithubWrite(_)
        | Call::IssueDraft(_) => true,
        // A worker's own egress masks an `Orchestra` brief again, and a
        // `Github` read takes no free text.
        Call::FindDir { .. }
        | Call::ListDir { .. }
        | Call::ReadFile { .. }
        | Call::Glob { .. }
        | Call::Grep { .. }
        | Call::CreateDir { .. }
        | Call::WriteFile { .. }
        | Call::EditFile { .. }
        | Call::ProposeBatch
        | Call::NeedsSpecification { .. }
        | Call::ListPanes
        | Call::ReadPane { .. }
        | Call::GitStatus
        | Call::GitDiff { .. }
        | Call::GitLog { .. }
        | Call::GitAdd { .. }
        | Call::GitInit
        | Call::GitCommit { .. }
        | Call::GitIdentitySet { .. }
        | Call::GitCommitReauthor
        | Call::GitBranchDelete { .. }
        | Call::GitFetch
        | Call::GitPull
        | Call::GitPush
        | Call::Orchestra(_)
        | Call::Github(_)
        | Call::MemoryNote(_)
        | Call::BoardRead => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::core::ai::memory::local::pii::PiiKind;
    use crate::core::ai::orchestra::brief::Brief;
    use crate::core::ai::orchestra::tools::OrchCall;
    use crate::core::ai::tools::Call;
    use crate::core::ai::tools::github::{GhCall, State};
    use crate::core::ai::tools::github_write::GhWrite;
    use crate::core::ai::tools::issue_draft::IssueDraft;
    use crate::core::menu::feedback::Kind;

    const MAIL: &str = "ana@example.com";

    type Text = dyn Fn(&str) -> String;

    fn vault() -> Vault {
        let mut v = Vault::default();
        v.placeholder(PiiKind::Email, MAIL);
        v
    }

    /// Every model-written text of `call` holds `[EMAIL_1]`; `real` holds the
    /// address instead.
    fn pairs() -> Vec<(Call, Call)> {
        let s = |t: &str| format!("{t} [EMAIL_1]");
        let r = |t: &str| format!("{t} {MAIL}");
        let brief = |f: &Text| Brief {
            goal: f("goal"),
            inputs: vec![f("in")],
            outputs: Some(vec![f("out")]),
            done_when: f("done"),
            out_of_scope: f("not"),
            extra: vec![("k".into(), f("extra"))],
            answers: Some(1),
            free_text: false,
        };
        let draft = |f: &Text| IssueDraft {
            kind: Kind::Bug,
            title: f("title"),
            description: f("body"),
        };
        let run = |f: &Text| json!({"program": f("p"), "args": [f("a"), "plain"], "cwd": f("c")});
        let ext = |f: &Text| json!({"to": f("to"), "n": 3, "deep": {"x": [f("y")]}});
        let both = |make: &dyn Fn(&Text) -> Call| (make(&s), make(&r));
        vec![
            both(&|f| {
                Call::GithubWrite(GhWrite::Comment {
                    number: 7,
                    body: f("b"),
                })
            }),
            both(&|f| {
                Call::GithubWrite(GhWrite::PrCreate {
                    title: f("t"),
                    body: f("b"),
                    draft: true,
                })
            }),
            both(&|f| Call::FindDir { query: f("q") }),
            both(&|f| Call::ListDir { path: f("p") }),
            both(&|f| Call::ReadFile {
                path: f("p"),
                lines: None,
            }),
            both(&|f| Call::Glob {
                pattern: f("g"),
                dir: Some(f("d")),
            }),
            both(&|f| Call::Grep {
                pattern: f("g"),
                dir: None,
            }),
            both(&|f| Call::RunInPane { command: f("echo") }),
            both(&|f| Call::CreateDir { path: f("d") }),
            both(&|f| Call::WriteFile {
                path: f("p"),
                content: f("c"),
            }),
            both(&|f| Call::EditFile {
                path: f("p"),
                old: f("o"),
                new: f("n"),
            }),
            both(&|f| Call::RunCommand { args: run(f) }),
            both(&|f| Call::NeedsSpecification { what: f("w") }),
            both(&|f| Call::GitDiff {
                staged: true,
                path: Some(f("p")),
            }),
            both(&|f| Call::GitLog {
                max_count: None,
                path: Some(f("p")),
            }),
            both(&|f| Call::GitAdd {
                paths: vec![f("a"), "b".into()],
            }),
            both(&|f| Call::GitCommit { message: f("m") }),
            both(&|f| Call::GitIdentitySet {
                name: f("n"),
                email: f("e"),
            }),
            both(&|f| Call::GitBranchDelete {
                branch: f("b"),
                force: false,
            }),
            both(&|f| Call::External {
                name: "srv_tool".into(),
                server: "srv".into(),
                tool: "tool".into(),
                args: ext(f),
            }),
            both(&|f| Call::IssueDraft(draft(f))),
            both(&|f| {
                Call::Orchestra(OrchCall::Spawn {
                    task: crate::core::ai::config::Task::Code,
                    prompt: f("p"),
                })
            }),
            both(&|f| Call::Orchestra(OrchCall::SpawnSimple { brief: brief(f) })),
            both(&|f| Call::Orchestra(OrchCall::Finish { summary: f("s") })),
            both(&|f| {
                Call::Orchestra(OrchCall::Correct {
                    spec: "S1".into(),
                    text: f("t"),
                    correction: f("c"),
                })
            }),
        ]
    }

    #[test]
    fn restore_visits_every_text_the_model_wrote_and_names_the_placeholder_once() {
        for (model, real) in pairs() {
            let (call, names) = restore(model.clone(), &vault());
            assert_eq!(call, real, "{model:?}");
            assert_eq!(names, ["[EMAIL_1]"], "{model:?}");
        }
    }

    #[test]
    fn an_unknown_placeholder_and_a_call_without_text_stay_as_they_are() {
        let call = Call::WriteFile {
            path: "a.txt".into(),
            content: "[EMAIL_9] and [REDACTED]".into(),
        };
        assert_eq!(restore(call.clone(), &vault()), (call, Vec::new()));
        for call in [Call::ProposeBatch, Call::ListPanes, Call::GitStatus] {
            assert_eq!(restore(call.clone(), &vault()), (call, Vec::new()));
        }
    }

    #[test]
    fn a_note_with_a_known_placeholder_is_named_and_any_other_call_or_note_is_not() {
        use crate::core::ai::memory::kind::MemKind;
        use crate::core::ai::tools::memory_note::MemoryNote;
        let note = |area: &str, text: &str, refs: &[&str]| {
            Call::MemoryNote(MemoryNote {
                kind: MemKind::Bugfix,
                area: area.into(),
                text: text.into(),
                refs: refs.iter().map(|r| (*r).into()).collect(),
            })
        };
        let v = vault();
        let named = |call: Call| note_placeholder(&call, &v).as_deref() == Some("[EMAIL_1]");
        assert!(named(note("a", "write to [EMAIL_1]", &[])));
        assert!(named(note("[EMAIL_1]", "plain", &[])));
        assert!(named(note("a", "plain", &["x", "[EMAIL_1]"])));
        assert_eq!(
            note_placeholder(&note("a", "[EMAIL_9] [REDACTED]", &[]), &v),
            None
        );
        assert_eq!(
            note_placeholder(&note("a", "[EMAIL_1]", &[]), &Vault::default()),
            None
        );
        let write = Call::WriteFile {
            path: "p".into(),
            content: "[EMAIL_1]".into(),
        };
        assert_eq!(note_placeholder(&write, &v), None);
    }

    #[test]
    fn reaches_network_follows_its_table() {
        let net = [
            Call::RunInPane {
                command: "x".into(),
            },
            Call::RunCommand { args: json!({}) },
            Call::External {
                name: "a_b".into(),
                server: "a".into(),
                tool: "b".into(),
                args: json!({}),
            },
            Call::IssueDraft(IssueDraft {
                kind: Kind::Idea,
                title: "t".into(),
                description: "d".into(),
            }),
            Call::GithubWrite(GhWrite::Comment {
                number: 1,
                body: "b".into(),
            }),
        ];
        let local = [
            Call::FindDir { query: "q".into() },
            Call::ReadFile {
                path: "p".into(),
                lines: None,
            },
            Call::WriteFile {
                path: "p".into(),
                content: "c".into(),
            },
            Call::EditFile {
                path: "p".into(),
                old: "o".into(),
                new: "n".into(),
            },
            Call::ProposeBatch,
            Call::ListPanes,
            Call::ReadPane {
                pane: 1,
                scrollback: None,
            },
            Call::GitStatus,
            Call::GitCommit {
                message: "m".into(),
            },
            Call::Github(GhCall::IssueView {
                number: 1,
                comments: false,
                repo: None,
            }),
            Call::Github(GhCall::IssueList {
                state: State::Open,
                limit: 5,
                repo: None,
            }),
            Call::Orchestra(OrchCall::Finish {
                summary: "s".into(),
            }),
        ];
        assert!(net.iter().all(reaches_network));
        assert!(!local.iter().any(reaches_network));
    }
}

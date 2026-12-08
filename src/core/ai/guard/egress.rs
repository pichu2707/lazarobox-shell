//! The one place a request is masked before it is built for an engine.

use super::{Guarded, Vault};
use crate::core::ai::chat::engine::{ChatRequest, Role};
use crate::core::ai::memory::redact::redact;

/// What one egress changed, for the notice of the turn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Report {
    /// Secrets masked in what is new this turn: the last user message.
    pub secrets: usize,
    /// Personal data items replaced this turn (none until placeholders ship).
    pub personal: usize,
}

/// `text` as it may leave for a cloud engine, and how many secrets it held.
/// A local turn gets it back as it is.
pub fn mask_text(text: &str, cloud: bool) -> (String, usize) {
    if !cloud {
        return (text.to_owned(), 0);
    }
    let out = redact(text);
    (out.text, out.hits)
}

/// `request` as it may leave for an engine. A local turn comes back as it is.
/// `_vault` is where personal data placeholders will be numbered; until they
/// ship nothing is put in it.
pub fn egress(mut request: ChatRequest, _vault: &mut Vault, cloud: bool) -> (Guarded, Report) {
    let mut report = Report::default();
    if !cloud {
        return (Guarded(request), report);
    }
    let mask = |text: &mut String| {
        let out = redact(text);
        *text = out.text;
        out.hits
    };
    mask(&mut request.system);
    if let Some(memory) = request.memory.as_mut() {
        mask(memory);
    }
    let last = request.messages.len().saturating_sub(1);
    for (at, message) in request.messages.iter_mut().enumerate() {
        let hits = mask(&mut message.content);
        if at == last && message.role == Role::User {
            report.secrets = hits;
        }
    }
    (Guarded(request), report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::chat::engine::{ChatMessage, Role, Tools};
    use crate::core::ai::tools::registry::FamilySet;

    const KEY: &str = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAA";

    fn request(history: &[(Role, &str)]) -> ChatRequest {
        ChatRequest {
            engine: "claude".into(),
            model: None,
            system: format!("system with {KEY}"),
            memory: Some(format!("memory: password=hunter2 and {KEY}")),
            messages: history
                .iter()
                .map(|(role, content)| ChatMessage {
                    role: *role,
                    content: (*content).into(),
                })
                .collect(),
            tools: Tools::Off,
            families: FamilySet::LEGACY,
            github_read: false,
            cloud: None,
            local_only: false,
            drive_grant: None,
            ollama: Default::default(),
            cache: Default::default(),
        }
    }

    #[test]
    fn a_local_turn_comes_back_byte_identical_with_nothing_to_report() {
        let sent = request(&[(Role::User, KEY)]);
        let (guarded, report) = egress(sent.clone(), &mut Vault::default(), false);
        assert_eq!(*guarded, sent);
        assert_eq!(report, Report::default());
    }

    #[test]
    fn a_cloud_turn_masks_the_system_prompt_the_memory_and_every_message() {
        let sent = request(&[
            (Role::User, &format!("first {KEY}")),
            (Role::Assistant, &format!("you wrote {KEY}")),
            (Role::User, "clave: hunter2"),
        ]);
        let (guarded, _) = egress(sent, &mut Vault::default(), true);
        let all = format!("{guarded:?}");
        assert!(!all.contains("AAAAAAAA"), "{all}");
        assert!(!all.contains("hunter2"), "{all}");
        assert_eq!(guarded.system, "system with [REDACTED]");
        assert_eq!(
            guarded.memory.as_deref(),
            Some("memory: password=[REDACTED] and [REDACTED]")
        );
        assert_eq!(guarded.messages[0].content, "first [REDACTED]");
        assert_eq!(guarded.messages[2].content, "clave: [REDACTED]");
    }

    #[test]
    fn a_text_is_masked_on_a_cloud_turn_and_counted_and_left_alone_on_a_local_one() {
        let text = format!("clave: hunter2 and {KEY}");
        assert_eq!(
            mask_text(&text, true),
            ("clave: [REDACTED] and [REDACTED]".to_owned(), 2)
        );
        assert_eq!(mask_text(&text, false), (text, 0));
    }

    #[test]
    fn guarding_twice_equals_guarding_once() {
        let sent = request(&[(Role::User, &format!("a {KEY} b"))]);
        let (once, first) = egress(sent, &mut Vault::default(), true);
        let (twice, second) = egress((*once).clone(), &mut Vault::default(), true);
        assert_eq!(twice, once);
        assert_eq!(first.secrets, 1);
        assert_eq!(second, Report::default());
    }

    #[test]
    fn only_the_last_user_message_counts_as_new() {
        let old = request(&[
            (Role::User, KEY),
            (Role::Assistant, "ok"),
            (Role::User, "hi"),
        ]);
        assert_eq!(egress(old, &mut Vault::default(), true).1.secrets, 0);
        let new = request(&[
            (Role::User, KEY),
            (Role::Assistant, "ok"),
            (Role::User, &format!("{KEY} and token=abc12345")),
        ]);
        assert_eq!(egress(new, &mut Vault::default(), true).1.secrets, 2);
        let reply = request(&[(Role::User, "hi"), (Role::Assistant, KEY)]);
        assert_eq!(egress(reply, &mut Vault::default(), true).1.secrets, 0);
    }

    // The engram worker answers over a loopback call, not a tool dispatch: its
    // reply reaches a model only inside `ChatRequest::memory`, which E1 masks.
    #[test]
    fn a_memory_block_from_an_engram_reply_is_masked_and_keeps_its_frame() {
        let mut sent = request(&[(Role::User, "hi")]);
        sent.memory = Some(format!(
            "<project-memory>\n- deploy with token={KEY} (decided 2026-01-02)\n</project-memory>"
        ));
        let (guarded, report) = egress(sent, &mut Vault::default(), true);
        assert_eq!(
            guarded.memory.as_deref(),
            Some(
                "<project-memory>\n- deploy with token=[REDACTED] (decided 2026-01-02)\n</project-memory>"
            )
        );
        assert_eq!(report.secrets, 0, "memory is not new content of the turn");
    }
}

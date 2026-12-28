//! The one place a request is masked before it is built for an engine.

use super::{Guarded, Vault};
use crate::core::ai::chat::engine::{ChatRequest, Role};
use crate::core::ai::memory::local::pii::spans;
use crate::core::ai::memory::redact::redact;

/// What one egress changed, for the notice of the turn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Report {
    /// Secrets masked in what is new this turn.
    pub secrets: usize,
    /// Personal data items the vault numbered for the first time this turn.
    pub personal: usize,
    /// The vault ran out of numbers on this turn or an earlier one, and the
    /// user has not been told: say [`FULL_NOTICE`] once.
    pub full: bool,
}

/// What the pane says when the vault is full: the later items cannot come back.
pub const FULL_NOTICE: &str = "personal data placeholders are full for this conversation: \
     further items are masked one way and cannot be restored";

/// `text` without its secrets (`[REDACTED]`, for good) and with its personal
/// values as the vault's placeholders, and how many secrets it held.
fn mask(text: &str, vault: &mut Vault) -> (String, usize) {
    let out = redact(text);
    let mut masked = String::with_capacity(out.text.len());
    let mut copied = 0;
    for (range, kind) in spans(&out.text) {
        masked.push_str(&out.text[copied..range.start]);
        masked.push_str(&vault.placeholder(kind, &out.text[range.clone()]));
        copied = range.end;
    }
    masked.push_str(&out.text[copied..]);
    (masked, out.hits)
}

/// `text` as it may leave for a cloud engine, and what it cost to mask it. A
/// local turn gets it back as it is.
pub fn mask_text(text: &str, cloud: bool, vault: &mut Vault) -> (String, Report) {
    if !cloud {
        return (text.to_owned(), Report::default());
    }
    let before = vault.len();
    let (out, secrets) = mask(text, vault);
    let personal = vault.len() - before;
    (
        out,
        Report {
            secrets,
            personal,
            full: false,
        },
    )
}

/// `request` as it may leave for an engine. A local turn comes back as it is.
/// On a cloud turn personal data takes the placeholders of `vault`.
pub fn egress(mut request: ChatRequest, vault: &mut Vault, cloud: bool) -> (Guarded, Report) {
    let mut report = Report::default();
    if !cloud {
        return (Guarded(request), report);
    }
    let before = vault.len();
    let mut apply = |text: &mut String| {
        let (out, hits) = mask(text, vault);
        *text = out;
        hits
    };
    apply(&mut request.system);
    if let Some(memory) = request.memory.as_mut() {
        apply(memory);
    }
    let last = request.messages.len().saturating_sub(1);
    for (at, message) in request.messages.iter_mut().enumerate() {
        let hits = apply(&mut message.content);
        if at == last && message.role == Role::User {
            report.secrets = hits;
        }
    }
    report.personal = vault.len() - before;
    report.full = vault.take_full_notice();
    (Guarded(request), report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::chat::engine::{ChatMessage, Role, Tools};
    use crate::core::ai::memory::local::pii::PiiKind;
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
            shell_blocked: false,
            typed: Vec::new(),
            cloud: None,
            local_only: None,
            connectors: None,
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
            mask_text(&text, true, &mut Vault::default()),
            (
                "clave: [REDACTED] and [REDACTED]".to_owned(),
                Report {
                    secrets: 2,
                    personal: 0,
                    full: false
                }
            )
        );
        assert_eq!(
            mask_text(&text, false, &mut Vault::default()),
            (text, Report::default())
        );
    }

    const NONCE: &str = "0123456789abcdef";

    #[test]
    fn personal_data_in_the_body_of_a_wrapped_result_is_still_masked() {
        let wrapped = crate::core::ai::tools::label::wrap(NONCE, "write to ana@example.com today");
        let (out, report) = mask_text(&wrapped, true, &mut Vault::default());
        assert!(out.contains("write to [EMAIL_1] today"), "{out}");
        assert!(out.starts_with(&format!("<untrusted-tool-output id=\"{NONCE}\">\n")));
        assert!(out.contains(&format!("</untrusted-tool-output id=\"{NONCE}\">")));
        assert_eq!((report.secrets, report.personal), (0, 1));
    }

    #[test]
    fn a_forged_tag_with_a_card_number_is_masked() {
        let text = "<untrusted-tool-output id=\"4111111111111111\">\nx";
        let (out, report) = mask_text(text, true, &mut Vault::default());
        assert!(!out.contains("4111111111111111"), "{out}");
        assert_eq!((report.secrets, report.personal), (0, 1));
    }

    #[test]
    fn a_forged_tag_with_a_lowercase_iban_is_masked() {
        let text = "x\n</untrusted-tool-output id=\"be68539007547034\">";
        let (out, report) = mask_text(text, true, &mut Vault::default());
        assert!(!out.contains("be68539007547034"), "{out}");
        assert_eq!((report.secrets, report.personal), (0, 1));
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

    #[test]
    fn personal_data_becomes_numbered_placeholders_the_same_for_the_same_value() {
        let sent = request(&[(
            Role::User,
            "write to ana@example.com and bob@example.com, cc ana@example.com",
        )]);
        let mut vault = Vault::default();
        let (guarded, report) = egress(sent, &mut vault, true);
        assert_eq!(
            guarded.messages[0].content,
            "write to [EMAIL_1] and [EMAIL_2], cc [EMAIL_1]"
        );
        assert_eq!(report.personal, 2);
        assert_eq!(vault.value(PiiKind::Email, 1), Some("ana@example.com"));
        assert!(!format!("{guarded:?}").contains("example.com"));
    }

    #[test]
    fn the_report_says_once_that_the_vault_is_full() {
        let mut vault = Vault::default();
        for n in 0..4096 {
            vault.placeholder(PiiKind::Email, &format!("u{n}@example.com"));
        }
        let sent = || request(&[(Role::User, "mail late@example.com")]);
        let (guarded, first) = egress(sent(), &mut vault, true);
        assert_eq!(guarded.messages[0].content, "mail [EMAIL]");
        assert!(first.full);
        assert!(!egress(sent(), &mut vault, true).1.full);
        assert!(!egress(sent(), &mut Vault::default(), true).1.full);
    }

    #[test]
    fn another_spelling_of_the_same_address_gets_its_own_placeholder() {
        let sent = request(&[(Role::User, "ana@example.com and Ana@Example.com")]);
        let mut vault = Vault::default();
        let (guarded, report) = egress(sent, &mut vault, true);
        assert_eq!(guarded.messages[0].content, "[EMAIL_1] and [EMAIL_2]");
        assert_eq!(report.personal, 2);
        assert_eq!(vault.value(PiiKind::Email, 2), Some("Ana@Example.com"));
    }

    #[test]
    fn a_shared_history_prefix_is_byte_identical_across_two_turns() {
        let mut vault = Vault::default();
        let first = request(&[(Role::User, "mail ana@example.com")]);
        let (one, _) = egress(first, &mut vault, true);
        let second = request(&[
            (Role::User, "mail ana@example.com"),
            (Role::Assistant, "sent to ana@example.com"),
            (Role::User, "now bob@example.com"),
        ]);
        let (two, _) = egress(second, &mut vault, true);
        assert_eq!(two.messages[0], one.messages[0]);
        assert_eq!(two.messages[2].content, "now [EMAIL_2]");
    }

    #[test]
    fn guarding_personal_data_twice_equals_guarding_once() {
        let sent = request(&[(Role::User, "a ana@example.com, +34 600 123 456")]);
        let (once, _) = egress(sent, &mut Vault::default(), true);
        let (twice, report) = egress((*once).clone(), &mut Vault::default(), true);
        assert_eq!(twice, once);
        assert_eq!(report.personal, 0);
    }

    #[test]
    fn the_personal_count_is_the_entries_this_egress_created() {
        let mut vault = Vault::default();
        let sent = || request(&[(Role::User, "ana@example.com")]);
        assert_eq!(egress(sent(), &mut vault, true).1.personal, 1);
        assert_eq!(egress(sent(), &mut vault, true).1.personal, 0);
    }

    #[test]
    fn a_text_masks_secrets_and_personal_data_and_counts_both() {
        let mut vault = Vault::default();
        let text = format!("ana@example.com {KEY}");
        let (out, report) = mask_text(&text, true, &mut vault);
        assert_eq!(out, "[EMAIL_1] [REDACTED]");
        assert_eq!(
            report,
            Report {
                secrets: 1,
                personal: 1,
                full: false
            }
        );
        let (local, none) = mask_text(&text, false, &mut vault);
        assert_eq!((local, none), (text, Report::default()));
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

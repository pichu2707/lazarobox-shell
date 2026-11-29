//! Response-shape checks and version parsing. Pure.

use serde_json::Value;

use super::{ModelFacts, marks::Tools, sanitize::clean};

/// `clean` for one-line text: newlines and tabs go too.
pub(crate) fn sanitize(text: &str) -> String {
    clean(text).chars().filter(|c| !c.is_control()).collect()
}

/// Models of a valid Ollama `/api/tags` body, or `None` for a foreign one.
pub fn ollama_tags(body: &[u8]) -> Option<Vec<String>> {
    Some(model_names(&array_field(body, "models")?, "name"))
}

/// Name and size in bytes of each model of a valid Ollama `/api/tags` body
/// that lists a size: same names as [`ollama_tags`].
pub fn ollama_tag_sizes(body: &[u8]) -> Option<Vec<(String, u64)>> {
    let items = array_field(body, "models")?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let name = model_names(std::slice::from_ref(item), "name").pop()?;
                let size = item.get("size").and_then(Value::as_u64)?;
                Some((name, size))
            })
            .take(MAX_MODELS)
            .collect(),
    )
}

/// Name, size and digest of each model of a valid Ollama `/api/tags` body;
/// tool support starts `Unknown`. Same names, in the same order, as
/// [`ollama_tags`]. A name that sanitising or the length cap changed would not
/// be the name Ollama knows, so its `/api/show` call finds no model and the
/// model stays `Unknown` (no mark) on purpose.
pub fn ollama_tag_facts(body: &[u8]) -> Option<Vec<ModelFacts>> {
    let items = array_field(body, "models")?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let name = model_names(std::slice::from_ref(item), "name").pop()?;
                let params = item
                    .pointer("/details/parameter_size")
                    .and_then(Value::as_str)
                    .and_then(super::marks::params_of);
                let digest = string_field(std::slice::from_ref(item), "digest")
                    .pop()
                    .filter(|digest| !digest.is_empty());
                let cloud = item
                    .get("remote_host")
                    .and_then(Value::as_str)
                    .is_some_and(|host| !host.is_empty());
                Some(ModelFacts {
                    engine: "ollama",
                    name,
                    params,
                    digest,
                    tools: Tools::Unknown,
                    window: None,
                    cloud,
                })
            })
            .take(MAX_MODELS)
            .collect(),
    )
}

/// Tool support from the `capabilities` of a `POST /api/show` reply.
pub fn show_tools(body: &[u8]) -> Tools {
    let Some(capabilities) = array_field(body, "capabilities") else {
        return Tools::Unknown;
    };
    if capabilities.iter().any(|c| c.as_str() == Some("tools")) {
        Tools::Yes
    } else {
        Tools::No
    }
}

/// The array under `key` of a JSON object body.
fn array_field(body: &[u8], key: &str) -> Option<Vec<Value>> {
    match serde_json::from_slice::<Value>(body).ok()? {
        Value::Object(mut obj) => match obj.remove(key)? {
            Value::Array(items) => Some(items),
            _ => None,
        },
        _ => None,
    }
}

/// String values of `key` in the object entries; other entries are skipped.
fn string_field(items: &[Value], key: &str) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| item.get(key)?.as_str().map(sanitize))
        .collect()
}

/// Model names under `key`: sanitized, non-empty, each capped at
/// `MAX_NAME` characters, at most `MAX_MODELS` of them.
fn model_names(items: &[Value], key: &str) -> Vec<String> {
    string_field(items, key)
        .into_iter()
        .filter(|name| !name.is_empty())
        .map(|name| name.chars().take(MAX_NAME).collect())
        .take(MAX_MODELS)
        .collect()
}

/// Models of a valid OpenAI-style `/v1/models` body. With an `owner`, at
/// least one entry must carry that `owned_by` marker.
pub fn openai_models(body: &[u8], owner: Option<&str>) -> Option<Vec<String>> {
    let items = array_field(body, "data")?;
    if let Some(owner) = owner
        && !string_field(&items, "owned_by").iter().any(|o| o == owner)
    {
        return None;
    }
    Some(model_names(&items, "id"))
}

/// Most codex models kept.
const MAX_CODEX_MODELS: usize = 64;

/// The listed models of a `codex debug models` output as `(label, slug)`,
/// ordered by the account's priority. Only `visibility == "list"` entries
/// count. A slug must be usable as a CLI model value (same rules as the chat
/// adapters: no leading `-`, no whitespace or control characters, at most
/// `MAX_NAME` characters) and not `default`; later duplicates are dropped.
/// The label is the display name, or the slug when that is empty. Anything
/// malformed yields an empty list.
pub fn codex_models(raw: &str) -> Vec<(String, String)> {
    codex_catalog(raw).unwrap_or_default()
}

/// [`codex_models`], but `None` when `raw` is not a catalog at all (not JSON,
/// or no `models` array), so a foreign shape differs from an empty list.
pub fn codex_catalog(raw: &str) -> Option<Vec<(String, String)>> {
    let items = array_field(raw.as_bytes(), "models")?;
    let mut found: Vec<(i64, String, String)> = items
        .iter()
        .filter(|item| item.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|item| {
            let slug = item.get("slug")?.as_str()?;
            if !valid_slug(slug) {
                return None;
            }
            let label = item
                .get("display_name")
                .and_then(Value::as_str)
                .map(sanitize)
                .map(|l| l.trim().chars().take(MAX_NAME).collect::<String>())
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| slug.to_owned());
            let priority = item.get("priority").and_then(Value::as_i64);
            Some((priority.unwrap_or(i64::MAX), label, slug.to_owned()))
        })
        .collect();
    // Stable: equal priorities keep the order codex printed.
    found.sort_by_key(|(priority, ..)| *priority);
    let mut seen = std::collections::HashSet::new();
    Some(
        found
            .into_iter()
            .filter(|(_, _, slug)| seen.insert(slug.clone()))
            .map(|(_, label, slug)| (label, slug))
            .take(MAX_CODEX_MODELS)
            .collect(),
    )
}

/// Whether a `claude -p /model` reply shows a paid model turn: the model
/// took a turn, or the reply has a cost. The CLI answers `/model` itself,
/// with neither.
pub fn claude_paid_turn(raw: &str) -> bool {
    let Ok(reply) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let turns = reply.get("num_turns").and_then(Value::as_u64).unwrap_or(0);
    let cost = reply
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    turns > 0 || cost > 0.0
}

/// The aliases of a `claude -p /model --output-format json` reply as
/// `(label, value)`, both the alias, in reply order. They are read from the
/// `Available: sonnet, opus, …, default, or a full model ID.` line of the
/// `result` text, wherever that line is: the list ends at the end of its line
/// or sentence, `or` and `and` join entries like commas, and a piece of more
/// than one word (`a full model ID`) is not an alias. An alias must be a safe
/// CLI value (see [`valid_slug`], plus `[` and `]` for `sonnet[1m]`) and not
/// `default`; repeats are dropped. `None` when the reply is not the CLI's own
/// successful answer (not JSON, not a `result`, an error, a turn the model
/// took) or has no `Available:` line; `Some` and empty when the line names
/// no alias.
pub fn claude_models(raw: &str) -> Option<Vec<(String, String)>> {
    let reply: Value = serde_json::from_str(raw).ok()?;
    let ok = reply.get("type")?.as_str() == Some("result")
        && reply.get("is_error").and_then(Value::as_bool) != Some(true)
        && reply
            .get("subtype")
            .is_none_or(|s| s.as_str() == Some("success"))
        // A slash command takes no model turn; with one, the list would be
        // the model's words.
        && reply.get("num_turns").and_then(Value::as_u64) == Some(0);
    if !ok {
        return None;
    }
    let text = reply.get("result")?.as_str()?;
    let (_, after) = text.split_once("Available:")?;
    let line = after.lines().next().unwrap_or_default();
    let sentence = line.split(". ").next().unwrap_or_default().trim();
    let sentence = sentence.strip_suffix('.').unwrap_or(sentence);
    let joined = format!(" {sentence} ")
        .replace(" or ", ",")
        .replace(" and ", ",");
    let mut seen = std::collections::HashSet::new();
    Some(
        joined
            .split(',')
            .map(str::trim)
            .filter(|alias| valid_alias(alias) && seen.insert(*alias))
            .map(|alias| (alias.to_owned(), alias.to_owned()))
            .take(MAX_CODEX_MODELS)
            .collect(),
    )
}

/// [`valid_slug`]'s rules, with the `[` and `]` of claude's `sonnet[1m]`
/// allowed too.
fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias != "default"
        && alias.len() <= MAX_NAME
        && !alias.starts_with('-')
        && alias
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:/@+[]".contains(c))
}

/// A slug that is safe to show and to pass as a CLI argument: printable ASCII
/// ids only (letters, digits and `._-:/@+`). That rules out whitespace,
/// control, bidi, zero-width and every other Unicode format or separator
/// character, so a model cannot be shown as something it is not.
fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug != "default"
        && slug.chars().count() <= MAX_NAME
        && !slug.starts_with('-')
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:/@+".contains(c))
        && clean(slug) == slug
}

/// Longest model name kept, in characters.
const MAX_NAME: usize = 128;

/// Most models kept from one engine.
const MAX_MODELS: usize = 256;

/// First non-empty stdout line, sanitized, trimmed and capped at 40
/// characters.
pub fn parse_version(stdout: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|line| sanitize(line).trim().to_string())
        .find(|line| !line.is_empty())
        .map(|line| {
            let capped: String = line.chars().take(40).collect();
            capped.trim_end().to_string()
        })
}

/// `(major, minor, patch)` of the first token of a version line that reads
/// like `x.y.z` (`2.1.302 (Claude Code)`, `codex-cli 0.130.0`, `v1.2.3`,
/// `2.1.259-beta.1`). `None` when no token does: the caller decides what an
/// unreadable version means. A pre-release counts as its base version
/// (`2.1.259-beta.1` is `2.1.259`). The tuple compares numerically, field by field.
pub fn version_triplet(line: &str) -> Option<(u32, u32, u32)> {
    line.split_whitespace().find_map(|token| {
        let mut parts = token.trim_start_matches('v').splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?;
        let digits = patch
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(patch.len());
        Some((major, minor, patch[..digits].parse().ok()?))
    })
}

#[cfg(test)]
pub(crate) mod claude_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(v: &[&str]) -> Option<Vec<String>> {
        Some(v.iter().map(|s| s.to_string()).collect())
    }

    const CODEX_FIXTURE: &str = include_str!("../../../tests/fixtures/codex/debug-models.json");

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(l, s)| (l.to_string(), s.to_string()))
            .collect()
    }

    #[test]
    fn codex_fixture_keeps_listed_models_by_priority() {
        assert_eq!(
            codex_models(CODEX_FIXTURE),
            pairs(&[
                ("GPT-6.1-Sol", "gpt-6.1-sol"),
                ("GPT-6-Astra", "gpt-6-astra"),
                ("GPT-6-Sol", "gpt-6-sol"),
                ("GPT-6-Luna", "gpt-6-luna"),
                ("GPT-5.6-Sol", "gpt-5.6-sol"),
                ("GPT-5.6-Terra", "gpt-5.6-terra"),
                ("GPT-5.6-Luna", "gpt-5.6-luna"),
            ])
        );
    }

    #[test]
    fn codex_sorts_by_priority_and_keeps_ties_stable() {
        let raw = r#"{"models":[
            {"slug":"c","display_name":"C","visibility":"list","priority":3},
            {"slug":"a","display_name":"A","visibility":"list","priority":1},
            {"slug":"b2","display_name":"B2","visibility":"list","priority":2},
            {"slug":"b1","display_name":"B1","visibility":"list","priority":2},
            {"slug":"z","display_name":"Z","visibility":"list"}]}"#;
        let slugs: Vec<_> = codex_models(raw).into_iter().map(|(_, s)| s).collect();
        assert_eq!(slugs, ["a", "b2", "b1", "c", "z"]);
    }

    #[test]
    fn codex_label_falls_back_to_the_slug() {
        let raw = r#"{"models":[
            {"slug":"a","visibility":"list","priority":1},
            {"slug":"b","display_name":"\u001b[31m","visibility":"list","priority":2}]}"#;
        assert_eq!(codex_models(raw), pairs(&[("a", "a"), ("b", "b")]));
    }

    #[test]
    fn codex_drops_invalid_hidden_and_duplicate_slugs() {
        let long = "x".repeat(129);
        let raw = format!(
            r#"{{"models":[
            {{"slug":"-flag","display_name":"F","visibility":"list","priority":1}},
            {{"slug":"has space","display_name":"S","visibility":"list","priority":2}},
            {{"slug":"tab\there","display_name":"T","visibility":"list","priority":3}},
            {{"slug":"nl\n","display_name":"N","visibility":"list","priority":4}},
            {{"slug":"","display_name":"E","visibility":"list","priority":5}},
            {{"slug":"default","display_name":"D","visibility":"list","priority":6}},
            {{"slug":"{long}","display_name":"L","visibility":"list","priority":7}},
            {{"slug":"hid","display_name":"H","visibility":"hide","priority":8}},
            {{"slug":"nov","display_name":"V","priority":9}},
            {{"slug":7,"display_name":"Num","visibility":"list","priority":10}},
            {{"slug":"ok","display_name":"OK","visibility":"list","priority":11}},
            {{"slug":"ok","display_name":"Again","visibility":"list","priority":12}},
            "junk", null]}}"#
        );
        assert_eq!(codex_models(&raw), pairs(&[("OK", "ok")]));
    }

    #[test]
    fn codex_rejects_invisible_and_non_ascii_slugs() {
        let bad = [
            "gpt\u{202e}x",
            "gpt\u{200b}x",
            "gpt\u{2028}x",
            "gpt\u{2029}x",
            "gpt\u{feff}x",
            "gpt\u{00a0}x",
            "gpt\u{00ad}x",
            "gpt\u{e0041}x",
            "gpt-\u{00e9}",
            "gpt\u{1b}[31m",
            "gpt/../x y",
        ];
        for slug in bad {
            let value = serde_json::json!({"models":[{"slug":slug,"display_name":"Name","visibility":"list","priority":1}]});
            assert_eq!(
                codex_models(&value.to_string()),
                Vec::<(String, String)>::new(),
                "{slug:?}"
            );
        }
    }

    #[test]
    fn codex_keeps_ordinary_model_ids() {
        for slug in ["gpt-6.1-sol", "o3_mini", "ns/model:tag", "a@b+c", "GPT5"] {
            let value = serde_json::json!({"models":[{"slug":slug,"display_name":"N","visibility":"list","priority":1}]});
            assert_eq!(
                codex_models(&value.to_string()),
                vec![("N".to_string(), slug.to_string())],
                "{slug}"
            );
        }
    }

    #[test]
    fn codex_labels_never_carry_invisible_characters() {
        let value = serde_json::json!({"models":[{"slug":"ok","display_name":"A\u{202e}B\u{200b}C","visibility":"list","priority":1}]});
        assert_eq!(
            codex_models(&value.to_string()),
            vec![("ABC".to_string(), "ok".to_string())]
        );
    }

    #[test]
    fn codex_caps_the_list_at_sixty_four() {
        let items: Vec<_> = (0..100)
            .map(|i| {
                format!(
                    r#"{{"slug":"m{i}","display_name":"M{i}","visibility":"list","priority":{i}}}"#
                )
            })
            .collect();
        let raw = format!(r#"{{"models":[{}]}}"#, items.join(","));
        let got = codex_models(&raw);
        assert_eq!(got.len(), 64);
        assert_eq!(got[63].1, "m63");
    }

    #[test]
    fn codex_malformed_inputs_are_empty() {
        for raw in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"models":{}}"#,
            r#"{"models":"x"}"#,
            r#"{"models":[]}"#,
            r#"{"models":[{"slug":"a""#,
        ] {
            assert_eq!(codex_models(raw), Vec::<(String, String)>::new(), "{raw}");
        }
    }

    #[test]
    fn ollama_lists_models_in_order() {
        let body = br#"{"models":[{"name":"llama3:8b"},{"name":"qwen2.5:7b"}]}"#;
        assert_eq!(ollama_tags(body), strs(&["llama3:8b", "qwen2.5:7b"]));
        assert_eq!(ollama_tags(br#"{"models":[]}"#), Some(vec![]));
    }

    #[test]
    fn ollama_ignores_partial_entries() {
        let body = br#"{"models":[{"name":"a"},{"tag":"b"},3]}"#;
        assert_eq!(ollama_tags(body), strs(&["a"]));
    }

    #[test]
    fn ollama_rejects_foreign_bodies() {
        assert_eq!(ollama_tags(br#"{"status":"ok"}"#), None);
        assert_eq!(ollama_tags(b"[]"), None);
        assert_eq!(ollama_tags(br#"{"models":"x"}"#), None);
        assert_eq!(ollama_tags(b"<html><body>It works</body></html>"), None);
    }
    #[test]
    fn lmstudio_checks_shape_only() {
        let body = br#"{"object":"list","data":[{"id":"gemma-3-4b"}]}"#;
        assert_eq!(openai_models(body, None), strs(&["gemma-3-4b"]));
        assert_eq!(openai_models(br#"{"data":[]}"#, None), Some(vec![]));
    }

    #[test]
    fn marker_is_required_for_owned_servers() {
        let llama = br#"{"data":[{"id":"m.gguf","owned_by":"llamacpp"},{"id":"x"},{"id":3}]}"#;
        assert_eq!(
            openai_models(llama, Some("llamacpp")),
            strs(&["m.gguf", "x"])
        );
        assert_eq!(openai_models(llama, Some("vllm")), None);
        let vllm = br#"{"data":[{"id":"qwen","owned_by":"vllm"}]}"#;
        assert_eq!(openai_models(vllm, Some("vllm")), strs(&["qwen"]));
        let foreign = br#"{"data":[{"id":"gpt-x","owned_by":"localai"}]}"#;
        assert_eq!(openai_models(foreign, Some("llamacpp")), None);
        assert_eq!(openai_models(br#"{"data":[]}"#, Some("llamacpp")), None);
    }

    #[test]
    fn openai_rejects_foreign_bodies() {
        for body in [
            &br#"{"status":"ok"}"#[..],
            br#"{"data":"x"}"#,
            b"[]",
            b"<html><body>It works</body></html>",
        ] {
            assert_eq!(openai_models(body, None), None);
            assert_eq!(openai_models(body, Some("llamacpp")), None);
        }
        assert_eq!(openai_models(br#"{"data":[]}"#, Some("llamacpp")), None);
    }
    #[test]
    fn version_is_the_first_non_empty_line() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(parse_version(b"codex 0.5.0\n"), some("codex 0.5.0"));
        assert_eq!(
            parse_version(b"\n\r\n  \r\ncodex 0.5.0\r\nother\r\n"),
            some("codex 0.5.0")
        );
    }

    #[test]
    fn version_is_capped_at_forty_characters() {
        let some = |s: String| Some(s);
        assert_eq!(
            parse_version("a".repeat(40).as_bytes()),
            some("a".repeat(40))
        );
        assert_eq!(
            parse_version("a".repeat(41).as_bytes()),
            some("a".repeat(40))
        );
    }

    #[test]
    fn version_strips_ansi_and_control_characters() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            parse_version(b"\x1b[31mcodex 1.0\x1b[0m\n"),
            some("codex 1.0")
        );
        assert_eq!(parse_version(b"co\x07de\x00x 1\x1b"), some("codex 1"));
        assert_eq!(parse_version("a\u{9b}b\u{85}c".as_bytes()), some("abc"));
        assert_eq!(parse_version(b"\x1b[0m\ncodex 2"), some("codex 2"));
    }

    #[test]
    fn version_is_trimmed_again_after_the_cap() {
        let raw = format!("{} tail", "a".repeat(39));
        assert_eq!(parse_version(raw.as_bytes()), Some("a".repeat(39)));
    }

    #[test]
    fn model_names_are_sanitized() {
        let body = "{\"models\":[{\"name\":\"ll\\u001b[31mama\\n3\"}]}";
        assert_eq!(ollama_tags(body.as_bytes()), strs(&["llama3"]));
        let openai = "{\"data\":[{\"id\":\"a\\u001b[0mb\\u0007\"}]}";
        assert_eq!(openai_models(openai.as_bytes(), None), strs(&["ab"]));
    }

    #[test]
    fn empty_output_has_no_version() {
        assert_eq!(parse_version(b""), None);
        assert_eq!(parse_version(b" \r\n\t\n"), None);
    }

    #[test]
    fn sanitize_strips_osc_sequences_with_either_terminator() {
        assert_eq!(sanitize("\x1b]0;title\x07x"), "x");
        assert_eq!(sanitize("\x1b]0;title\x1b\\x"), "x");
        assert_eq!(sanitize("a\x1b]8;;http://e\x07link\x1b]8;;\x07b"), "alinkb");
        assert_eq!(sanitize("a\x1b]0;never ends"), "a");
    }

    #[test]
    fn sanitize_covers_csi_intermediate_and_final_byte_edges() {
        assert_eq!(sanitize("\x1b[1 qx"), "x");
        assert_eq!(sanitize("\x1b[@x"), "x");
        assert_eq!(sanitize("\x1b[?25~x"), "x");
        assert_eq!(sanitize("\x1b[/~x"), "x");
        assert_eq!(sanitize("\x1b[\u{7f}x"), "x");
    }

    #[test]
    fn sanitize_drops_bidi_and_format_characters() {
        assert_eq!(sanitize("exe\u{202e}gnp.txt"), "exegnp.txt");
        for c in [
            '\u{200b}',
            '\u{200f}',
            '\u{202a}',
            '\u{202e}',
            '\u{2066}',
            '\u{2069}',
            '\u{feff}',
            '\u{061c}',
            '\u{2028}',
            '\u{2029}',
            '\u{00ad}',
            '\u{2060}',
            '\u{2064}',
            '\u{206a}',
            '\u{206f}',
            '\u{e0000}',
            '\u{e0041}',
            '\u{e007f}',
        ] {
            assert_eq!(sanitize(&format!("a{c}b")), "ab", "U+{:04X}", c as u32);
        }
        assert_eq!(
            sanitize("a\u{200a}\u{2010}\u{2027}\u{202f}\u{2065}\u{2070}\u{00ac}\u{00ae}\u{e0080}b"),
            "a\u{200a}\u{2010}\u{2027}\u{202f}\u{2065}\u{2070}\u{00ac}\u{00ae}\u{e0080}b"
        );
    }

    fn names(n: usize, len: usize) -> Vec<u8> {
        let items: Vec<String> = (0..n)
            .map(|i| {
                format!(
                    "{{\"name\":\"{}\"}}",
                    format!("{i:x}")
                        .repeat(len)
                        .chars()
                        .take(len)
                        .collect::<String>()
                )
            })
            .collect();
        format!("{{\"models\":[{}]}}", items.join(",")).into_bytes()
    }

    #[test]
    fn model_names_are_capped_at_128_characters() {
        let long = |n: usize| format!("{{\"models\":[{{\"name\":\"{}\"}}]}}", "a".repeat(n));
        assert_eq!(ollama_tags(long(128).as_bytes()), strs(&[&"a".repeat(128)]));
        assert_eq!(ollama_tags(long(129).as_bytes()), strs(&[&"a".repeat(128)]));
        let wide = format!("{{\"data\":[{{\"id\":\"{}\"}}]}}", "é".repeat(200));
        assert_eq!(
            openai_models(wide.as_bytes(), None),
            strs(&[&"é".repeat(128)])
        );
    }

    #[test]
    fn the_model_list_is_capped_at_256_entries() {
        assert_eq!(ollama_tags(&names(256, 3)).map(|m| m.len()), Some(256));
        assert_eq!(ollama_tags(&names(257, 3)).map(|m| m.len()), Some(256));
    }

    #[test]
    fn names_that_sanitize_to_empty_are_dropped() {
        let body = "{\"models\":[{\"name\":\"\\u001b[0m\"},{\"name\":\"\"},{\"name\":\"\\u202e\"},{\"name\":\"ok\"}]}";
        assert_eq!(ollama_tags(body.as_bytes()), strs(&["ok"]));
        let openai = "{\"data\":[{\"id\":\"\\u001b]0;t\\u0007\"},{\"id\":\"m\"}]}";
        assert_eq!(openai_models(openai.as_bytes(), None), strs(&["m"]));
    }

    #[test]
    fn version_triplet_reads_the_numbers_of_a_version_line() {
        assert_eq!(version_triplet("2.1.302 (Claude Code)"), Some((2, 1, 302)));
        assert_eq!(version_triplet("codex-cli 0.130.0"), Some((0, 130, 0)));
        assert_eq!(version_triplet("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(version_triplet("2.1.259-beta.1"), Some((2, 1, 259)));
    }

    #[test]
    fn version_triplet_compares_numerically_not_as_text() {
        assert!(version_triplet("2.1.1000") > version_triplet("2.1.259"));
        assert!(version_triplet("2.10.0") > version_triplet("2.9.9"));
        assert!(version_triplet("2.1.9") < version_triplet("2.1.10"));
    }

    #[test]
    fn version_triplet_is_none_for_what_is_not_a_version() {
        for line in ["", "version unknown", "claude", "2.1", "a.b.c", "1.2.x"] {
            assert_eq!(version_triplet(line), None, "{line:?}");
        }
    }

    const TAGS: &[u8] = include_bytes!("../../../tests/fixtures/ollama/api-tags.json");
    const SHOW_TOOLS: &[u8] =
        include_bytes!("../../../tests/fixtures/ollama/api-show-llama3.2-3b-ctx.json");
    const SHOW_DEEPSEEK: &[u8] =
        include_bytes!("../../../tests/fixtures/ollama/api-show-deepseek-r1-70b.json");
    const SHOW_EMBED: &[u8] =
        include_bytes!("../../../tests/fixtures/ollama/api-show-nomic-embed-text-latest.json");
    const SHOW_FULL: &[u8] =
        include_bytes!("../../../tests/fixtures/ollama/api-show-llama3.2-3b-ctx-full.json");
    const SHOW_OLD: &[u8] = include_bytes!("../../../tests/fixtures/ollama/api-show-old.json");

    #[test]
    fn show_tools_reads_the_recorded_replies() {
        assert_eq!(show_tools(SHOW_TOOLS), Tools::Yes);
        // The tags of this model omit `tools`; show is the source of truth.
        assert_eq!(show_tools(SHOW_DEEPSEEK), Tools::Yes);
        assert_eq!(show_tools(SHOW_EMBED), Tools::No);
    }

    #[test]
    fn show_tools_reads_a_realistic_full_reply() {
        assert!(SHOW_FULL.len() > 4 * 1024);
        assert_eq!(show_tools(SHOW_FULL), Tools::Yes);
    }

    #[test]
    fn show_tools_is_unknown_when_nothing_was_read() {
        assert_eq!(show_tools(SHOW_OLD), Tools::Unknown);
        assert_eq!(show_tools(b"not json"), Tools::Unknown);
        assert_eq!(show_tools(b"[]"), Tools::Unknown);
        assert_eq!(show_tools(br#"{"capabilities":"tools"}"#), Tools::Unknown);
        assert_eq!(show_tools(b""), Tools::Unknown);
    }

    #[test]
    fn tag_facts_mark_a_model_the_daemon_says_runs_on_a_remote_host() {
        let body = br#"{"models":[
            {"name":"a:cloud","remote_host":"https://ollama.com:443","remote_model":"a"},
            {"name":"renamed","remote_host":"https://ollama.com:443"},
            {"name":"empty","remote_host":""},
            {"name":"local:3b"}]}"#;
        let cloud: Vec<bool> = ollama_tag_facts(body)
            .unwrap()
            .iter()
            .map(|f| f.cloud)
            .collect();
        assert_eq!(cloud, [true, true, false, false]);
    }

    #[test]
    fn tag_facts_carry_name_size_and_digest() {
        let facts = ollama_tag_facts(TAGS).unwrap();
        let names: Vec<_> = facts.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "deepseek-r1:70b",
                "llama3.2:3b-ctx",
                "nomic-embed-text:latest"
            ]
        );
        assert_eq!(names, ollama_tags(TAGS).unwrap());
        assert_eq!(facts[0].params, Some(70_600_000_000));
        assert_eq!(facts[1].params, Some(3_200_000_000));
        assert_eq!(facts[2].params, Some(137_000_000));
        assert!(facts[0].digest.as_deref().unwrap().starts_with("d37b54d0"));
        assert!(
            facts
                .iter()
                .all(|f| f.engine == "ollama" && f.tools == Tools::Unknown)
        );
    }

    #[test]
    fn tag_facts_without_a_size_have_no_params() {
        let body = br#"{"models":[{"name":"a:1","digest":"x"},{"name":"b:1","details":{"parameter_size":"junk"}}]}"#;
        let facts = ollama_tag_facts(body).unwrap();
        assert_eq!(facts[0].params, None);
        assert_eq!(facts[0].digest.as_deref(), Some("x"));
        assert_eq!(facts[1].params, None);
        assert_eq!(facts[1].digest, None);
    }

    // Spec (ollama-download, Delete through the local server): the size kept.
    #[test]
    fn tag_sizes_keep_the_listed_size_and_skip_a_model_without_one() {
        let body = br#"{"models":[{"name":"a:1","size":2400000000},{"name":"b:1"},{"name":"c:1","size":"junk"}]}"#;
        assert_eq!(
            ollama_tag_sizes(body),
            Some(vec![("a:1".to_owned(), 2_400_000_000)])
        );
        assert_eq!(ollama_tag_sizes(b"{}"), None);
    }

    #[test]
    fn tag_facts_of_a_foreign_body_are_none() {
        assert_eq!(ollama_tag_facts(b"{}"), None);
        assert_eq!(ollama_tag_facts(b"nope"), None);
    }
}

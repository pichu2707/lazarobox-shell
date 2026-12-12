use super::*;

// Spec (A repository file can only tighten): the only key is `[ai] local_only`.
#[test]
fn true_is_a_rule_false_and_a_missing_key_are_none() {
    assert_eq!(parse_policy("[ai]\nlocal_only = true\n"), Ok(true));
    assert_eq!(parse_policy("[ai]\nlocal_only = false\n"), Ok(false));
    assert_eq!(parse_policy("[ai]\n"), Ok(false));
    assert_eq!(parse_policy(""), Ok(false));
}

#[test]
fn every_other_shape_fails_closed_with_its_problem() {
    for (text, problem) in [
        (
            "[ai]\nlocal_only = \"yes\"\n",
            "ai.local_only: expected true or false",
        ),
        (
            "[ai]\nlocal_only = 1\n",
            "ai.local_only: expected true or false",
        ),
        ("[ai]\nengines = [\"ollama\"]\n", "unknown key: ai.engines"),
        (
            "[ai]\nlocal_only = true\nextra = 1\n",
            "unknown key: ai.extra",
        ),
        ("local_only = true\n", "unknown key: local_only"),
        ("[other]\nx = 1\n", "unknown key: other"),
        ("ai = 3\n", "unknown key: ai"),
        ("[ai\nlocal_only", "not valid TOML"),
        ("not toml at all", "not valid TOML"),
    ] {
        assert_eq!(parse_policy(text), Err(problem.to_owned()), "{text:?}");
    }
}

#[test]
fn the_notice_names_the_file_and_the_problem() {
    let policy = RepoPolicy::failed("/w/acme/.lzr/policy.toml".into(), "larger than 4 KiB");
    assert_eq!(
        policy.notice().as_deref(),
        Some(
            "/w/acme/.lzr/policy.toml: larger than 4 KiB \
             (this project is local only until this is fixed)"
        )
    );
    assert_eq!(
        RepoPolicy::local("/w/.lzr/policy.toml".into()).notice(),
        None
    );
}

// Review W1: the key comes from an untrusted file; the whole line is clean.
#[test]
fn a_hostile_key_reaches_the_notice_without_control_or_format_characters() {
    let text = "[ai]\n\"a\\u001b[31m\\nb\\u202ec\\u0007\" = 1\n";
    let problem = parse_policy(text).unwrap_err();
    let line = RepoPolicy::failed("/w/.lzr/policy.toml".into(), problem)
        .notice()
        .unwrap();
    assert!(
        line.chars()
            .all(|c| !c.is_control() && !crate::core::ai::sanitize::is_format(c)),
        "{line:?}"
    );
    assert!(
        line.starts_with("/w/.lzr/policy.toml: unknown key: ai.a"),
        "{line:?}"
    );
    assert!(line.ends_with("(this project is local only until this is fixed)"));
}

#[test]
fn a_long_key_is_cut_in_the_notice() {
    let problem = parse_policy(&format!("[ai]\n{} = 1\n", "k".repeat(500))).unwrap_err();
    assert!(problem.chars().count() < 100, "{problem}");
    assert!(problem.starts_with("unknown key: ai.kkk"));
}

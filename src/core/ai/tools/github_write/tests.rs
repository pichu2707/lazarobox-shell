use serde_json::json;

use super::*;
use crate::core::ai::tools::{
    Access, Call,
    github::slug_of,
    mcp::refusal_text,
    parse_call_in,
    registry::{Family, FamilySet},
    registry_with,
};

fn set() -> FamilySet {
    FamilySet::LEGACY.with(Family::Github).with(Family::Write)
}

fn slug() -> Slug {
    slug_of("https://github.com/o/r.git").unwrap()
}

fn comment(body: &str) -> GhWrite {
    GhWrite::Comment {
        number: 7,
        body: body.to_owned(),
    }
}

fn parsed(args: Value) -> Result<Call, ToolError> {
    parse_call_in("gh_issue_comment", &args, &Default::default(), set())
}

#[test]
fn the_comment_is_offered_only_with_github_and_write() {
    let has = |set| {
        registry_with(&[], set)
            .iter()
            .any(|t| t.name == "gh_issue_comment")
    };
    assert!(has(set()));
    for off in [
        FamilySet::LEGACY,
        FamilySet::LEGACY.with(Family::Github),
        FamilySet::LEGACY.with(Family::Write),
        FamilySet::LEGACY.with(Family::GithubWrite),
    ] {
        assert!(!has(off));
        assert_eq!(
            parse_call_in(
                "gh_issue_comment",
                &json!({"number": 7, "body": "b"}),
                &Default::default(),
                off
            ),
            Err(ToolError::UnknownTool)
        );
    }
    let listed = registry_with(&[], set());
    let tool = listed
        .iter()
        .find(|t| t.name == "gh_issue_comment")
        .unwrap();
    assert_eq!(tool.access, Access::Write);
    assert_eq!(tool.schema["required"], json!(["number", "body"]));
}

#[test]
fn no_toolset_of_a_run_has_it() {
    use crate::core::ai::orchestra::Toolset;
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Orchestrator] {
        assert!(
            !toolset.families().contains(Family::GithubWrite),
            "{toolset:?}"
        );
    }
}

#[test]
fn a_body_is_kept_byte_for_byte() {
    let body = "  a\r\n\tb \u{200b}\n\n";
    assert_eq!(
        parsed(json!({"number": 7, "body": body})),
        Ok(Call::GithubWrite(comment(body)))
    );
}

#[test]
fn a_bad_argument_is_refused_with_its_reason_and_never_cut() {
    let long = "a".repeat(BODY_MAX + 1);
    for (args, error) in [
        (json!({"number": 0, "body": "b"}), ToolError::PostNumber),
        (json!({"number": -3, "body": "b"}), ToolError::PostNumber),
        (
            json!({"number": 4_294_967_296_u64, "body": "b"}),
            ToolError::PostNumber,
        ),
        (json!({"number": "7", "body": "b"}), ToolError::WrongType),
        (json!({"number": 7}), ToolError::MissingArgument),
        (json!({"number": 7, "body": " \n\t"}), ToolError::PostEmpty),
        (
            json!({"number": 7, "body": "\u{200b}\u{2800}"}),
            ToolError::PostEmpty,
        ),
        (json!({"number": 7, "body": long}), ToolError::PostLong),
        (
            json!({"number": 7, "body": "b", "repo": "x/y"}),
            ToolError::ExtraArgument,
        ),
    ] {
        assert_eq!(parsed(args), Err(error), "{error:?}");
    }
    let full = "a".repeat(BODY_MAX);
    assert!(parsed(json!({"number": 7, "body": full})).is_ok());
    assert!(refusal_text(ToolError::PostLong).contains(&BODY_MAX.to_string()));
}

#[test]
fn rows_and_debug_never_hold_the_body() {
    let call = Call::GithubWrite(comment("hunter2 body"));
    assert_eq!((call.name(), &*call.argument()), ("gh_issue_comment", "#7"));
    let debug = format!("{call:?}");
    assert!(!debug.contains("hunter2"), "{debug}");
    assert!(call.is_github_write() && !call.is_github() && !call.is_write());
}

#[test]
fn the_argv_is_fixed_and_the_body_is_not_in_it() {
    assert_eq!(
        comment("--web").argv(&slug()).join(" "),
        "issue comment 7 --repo github.com/o/r --body-file -"
    );
}

#[test]
fn a_link_counts_only_for_this_repository_and_number() {
    let write = comment("b");
    for good in [
        "https://github.com/o/r/issues/7#issuecomment-12\n",
        "https://github.com/O/R/pull/7#issuecomment-12",
    ] {
        assert_eq!(
            write.link(good, &slug()).as_deref(),
            Some(good.trim_end()),
            "{good}"
        );
    }
    for bad in [
        "",
        "https://github.com/o/r/issues/8#issuecomment-12",
        "https://github.com/o/r/issues/7",
        "https://github.com/o/r/issues/7#issuecomment-",
        "https://github.com/o/r/issues/7#issuecomment-1x",
        "https://github.com/o/other/issues/7#issuecomment-12",
        "https://github.com.evil.test/o/r/issues/7#issuecomment-12",
        "https://github.com/o/r/issues/7#issuecomment-12\nmore",
        "é",
    ] {
        assert_eq!(write.link(bad, &slug()), None, "{bad}");
    }
}

#[test]
fn a_secret_is_named_by_its_kind_and_not_repeated() {
    for (text, kind) in [
        ("see ghp_AAAAAAAAAAAAZZZZ", "a GitHub token"),
        ("glpat-AAAAAAAAZZZZ", "a GitLab token"),
        ("sk-AAAAAAAAZZZZ", "an API key"),
        ("AKIAAAAAAAAAAAAAZZZZ", "an AWS access key"),
        (
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----",
            "a private key or certificate",
        ),
        ("https://me:AAAAZZZZ@example.com", "a password in a URL"),
        (
            "password = AAAAZZZZ",
            "the value of a password, token or key",
        ),
        // A hidden character does not hide a token.
        ("ghp_AAAA\u{200b}AAAAAAAAZZZZ", "a GitHub token"),
    ] {
        assert_eq!(comment(text).secret(), Some(kind), "{text}");
    }
    for plain in [
        "fixed in 98d7607118cc2d0a5d8f1a7e2d6b9c0f11223344",
        "the file feat/github-write-tools-and-more-words-here",
        "token handling is better now",
    ] {
        assert_eq!(comment(plain).secret(), None, "{plain}");
    }
}

#[test]
fn mentions_name_everyone_who_may_be_notified() {
    let text = "@ana and (@Bob), @ana again; mail me@example.com, @org/team-1.\n\
                `@types/node` &#64;carl @ no \\@dan @_x";
    assert_eq!(
        mentions(text),
        [
            "@ana",
            "@Bob",
            "@org/team-1",
            "@types/node",
            "@carl",
            "@dan",
            "@_x"
        ]
    );
    assert!(mentions("no one: a@b.c").is_empty());
}

#[test]
fn the_probe_tells_who_reads_and_refuses_a_renamed_repository() {
    let read = |json: Value| read_repo(&json, &slug());
    let vis = |v: &str| read(json!({"nameWithOwner": "O/r", "visibility": v}));
    assert_eq!(vis("PUBLIC"), Ok(Visibility::Public));
    assert_eq!(vis("PRIVATE"), Ok(Visibility::Private));
    assert_eq!(vis("INTERNAL"), Ok(Visibility::Internal));
    assert_eq!(vis("?"), Ok(Visibility::Unknown));
    assert_eq!(read(json!({})), Ok(Visibility::Unknown));
    let moved = read(json!({"nameWithOwner": "new/name", "visibility": "PUBLIC"}));
    let why = moved.unwrap_err();
    assert!(why.contains("now new/name"), "{why}");
}

#[test]
fn only_a_proof_that_nothing_was_sent_counts_as_refused() {
    for refused in [
        "GraphQL: Could not resolve to an issue or pull request with the number of 7. (repository.issue)",
        "GraphQL: Resource not accessible by personal access token (addComment)",
        "HTTP 403: Must have admin rights (https://api.github.com/graphql)",
        "HTTP 422: Validation Failed",
        "GraphQL: API rate limit exceeded",
        "error connecting to api.github.com\ncheck your internet connection",
        "GraphQL: This issue is locked (addComment)",
    ] {
        assert!(matches!(left(refused), Left::Refused(_)), "{refused}");
    }
    for unknown in [
        "",
        "HTTP 502: Bad Gateway",
        "GraphQL: Something went wrong while executing your query",
        "Post \"https://api.github.com/graphql\": net/http: TLS handshake timeout",
        "unexpected EOF",
        "connection reset by peer",
    ] {
        assert_eq!(left(unknown), Left::Unknown, "{unknown}");
    }
}

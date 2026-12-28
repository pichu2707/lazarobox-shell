use serde_json::json;

use super::*;
use crate::core::ai::tools::github::slug_of;

fn slug() -> Slug {
    slug_of("https://github.com/o/r.git").unwrap()
}

fn comment(body: &str) -> GhWrite {
    GhWrite::Comment {
        number: 7,
        body: body.to_owned(),
    }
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

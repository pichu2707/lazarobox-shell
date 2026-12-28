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
    let (argv, stdin) = comment("--web").request(&slug(), None).unwrap();
    assert_eq!(
        argv.join(" "),
        "issue comment 7 --repo github.com/o/r --body-file -"
    );
    assert_eq!(stdin, b"--web");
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
    for (word, visibility) in [
        ("PUBLIC", Visibility::Public),
        ("PRIVATE", Visibility::Private),
        ("INTERNAL", Visibility::Internal),
        ("?", Visibility::Unknown),
    ] {
        assert_eq!(vis(word).unwrap().visibility, visibility);
    }
    let bare = read(json!({})).unwrap();
    assert_eq!(
        (bare.visibility, bare.default_branch),
        (Visibility::Unknown, None)
    );
    let branch = read(json!({"defaultBranchRef": {"name": "main"}})).unwrap();
    assert_eq!(branch.default_branch.as_deref(), Some("main"));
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

fn pr(title: &str, body: &str) -> GhWrite {
    GhWrite::PrCreate {
        title: title.to_owned(),
        body: body.to_owned(),
        draft: false,
    }
}

fn pull() -> Pull {
    Pull {
        head: "feat/x".to_owned(),
        sha: "a".repeat(40),
        base: "main".to_owned(),
        commits: 1,
        subjects: vec!["feat: x".to_owned()],
    }
}

#[test]
fn a_pull_request_takes_a_title_a_body_and_a_draft_flag_only() {
    let call = |args: Value| parse_call_in("gh_pr_create", &args, &Default::default(), set());
    assert_eq!(
        call(json!({"title": "t", "body": " b\r\n"})),
        Ok(Call::GithubWrite(pr("t", " b\r\n")))
    );
    let draft = call(json!({"title": "t", "body": "b", "draft": true})).unwrap();
    assert_eq!(
        (draft.name(), &*draft.argument()),
        ("gh_pr_create", "draft")
    );
    for key in ["base", "head", "repo", "reviewer", "label", "web"] {
        assert_eq!(
            call(json!({"title": "t", "body": "b", key: "x"})),
            Err(ToolError::ExtraArgument),
            "{key}"
        );
    }
    for (title, error) in [
        (" ".to_owned(), ToolError::PostEmpty),
        ("a\nb".to_owned(), ToolError::PostTitleLines),
        ("a\u{1b}[1m".to_owned(), ToolError::PostTitleLines),
        ("é".repeat(TITLE_MAX + 1), ToolError::PostTitleLong),
    ] {
        assert_eq!(call(json!({"title": title, "body": "b"})), Err(error));
    }
    assert!(call(json!({"title": "é".repeat(TITLE_MAX), "body": "b"})).is_ok());
    assert_eq!(
        call(json!({"title": "t", "body": ""})),
        Err(ToolError::PostEmpty)
    );
    let github_only = FamilySet::LEGACY.with(Family::Github);
    assert_eq!(
        parse_call_in(
            "gh_pr_create",
            &json!({"title": "t", "body": "b"}),
            &Default::default(),
            github_only
        ),
        Err(ToolError::UnknownTool)
    );
}

#[test]
fn a_pull_request_goes_as_json_on_stdin_with_the_branches_of_the_host() {
    let write = pr("--title \"x\"", "b\r\n\u{200b}");
    assert_eq!(write.request(&slug(), None), None);
    let (argv, stdin) = write.request(&slug(), Some(&pull())).unwrap();
    assert_eq!(
        argv.join(" "),
        "api --hostname github.com --method POST repos/o/r/pulls --jq .html_url --input -"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&stdin).unwrap(),
        json!({
            "title": "--title \"x\"", "body": "b\r\n\u{200b}", "draft": false,
            "head": "feat/x", "base": "main",
        })
    );
    let good = "https://github.com/o/r/pull/12\n";
    assert_eq!(write.link(good, &slug()).as_deref(), Some(good.trim_end()));
    for bad in [
        "https://github.com/o/r/issues/12",
        "https://github.com/o/r/pull/12/files",
        "https://github.com/x/r/pull/12",
    ] {
        assert_eq!(write.link(bad, &slug()), None, "{bad}");
    }
}

/// A filler for a token of `n` characters.
fn fill(n: usize) -> String {
    format!("{}ZZZZ", "A".repeat(n - 4))
}

#[test]
fn more_kinds_of_secret_are_refused() {
    let f = fill(24);
    for text in [
        format!("GOCSPX-{f}"),
        format!("ya29.{f}"),
        format!("SG.{f}.{f}"),
        format!("shpat_{f}"),
        format!("dop_v1_{f}"),
        format!("pypi-{f}"),
        format!("xapp-1-{f}"),
        format!("AGE-SECRET-KEY-1{f}"),
        format!("https://hooks.slack.com/services/T0/B0/{f}"),
        format!("https://discord.com/api/webhooks/11/{f}"),
        format!("https://api.telegram.org/bot111111111:{}", fill(35)),
        format!("AccountName=x;AccountKey={f}=="),
        format!("https://{f}@example.com/x"),
        "**Password:** AAAA1111".to_owned(),
        "**Password**: `AAAA1111`".to_owned(),
        "the password is AAAAzzzz1111".to_owned(),
        "password AAAAzzzz1111".to_owned(),
        "| password | AAAA1111 |".to_owned(),
        "| user | password |\n|---|---|\n| ana | AAAA1111 |".to_owned(),
        "machine h.example\n  login ana\n  password aaaazzzz".to_owned(),
        "KEY=AAAA1111AAAAzzzz".to_owned(),
        "AUTH=AAAA1111AAAAzzzz".to_owned(),
        "signingKey: \"AAAA1111AAAAzzzz\"".to_owned(),
        // Split or written in another way.
        "&#103;hp_AAAAAAAAAAAAZZZZ".to_owned(),
        "&#x0067;hp&#0095;AAAAAAAAAAAAZZZZ".to_owned(),
        "ghp\\_AAAAAAAAAAAAZZZZ".to_owned(),
        "ghp_AAAA\u{2065}AAAAAAAAZZZZ".to_owned(),
        "ghp_AAAA\u{301}AAAAAAAAZZZZ".to_owned(),
        "ghp_AAAA\u{1161}AAAAAAAAZZZZ".to_owned(),
        "ghp_AAAA\u{180b}AAAAAAAAZZZZ".to_owned(),
        "密ghp_AAAAAAAAAAAAZZZZ".to_owned(),
    ] {
        assert!(comment(&text).secret().is_some(), "{text}");
    }
}

#[test]
fn ordinary_text_about_secrets_is_not_refused() {
    for text in [
        "The password is required, and the token expires after 30 minutes.",
        "Password: must be at least 12 characters",
        "The password field is hidden; the login form password box is not.",
        "The secret is stored with PBKDF2WithHmacSHA256 and the token is base64-encoded.",
        "password is SHA256-hashed",
        "Use Bearer authentication. The Bearer token goes in the header.",
        "token: ${{ secrets.GITHUB_TOKEN }}",
        "tokens: 1200 in, 300 out",
        "password: string",
        "set KEY=value and AUTH=basic",
        "primaryKey: user_id, cacheKey: users-v2-list, sortKey: created_at",
        "| password | string | required |\n| token | text | no |",
        "| model | tokens |\n|---|---|\n| a | 1200 |",
        "git clone ssh://git@github.com/o/r and https://ana@example.com",
        "see https://hooks.slack.com/services and pypi-attestations, SG.x",
        "the token v1.2.3 parser in src/token.rs::parse(2)",
        "La contraseña es obligatoria.",
    ] {
        assert_eq!(comment(text).secret(), None, "{text}");
    }
    for plain in [
        "The password is required.",
        "set KEY=value",
        "primaryKey: user_id",
        "https://ana@example.com",
        "tokens: 1200",
    ] {
        assert_eq!(comment(plain).found(), Found::Nothing, "{plain}");
    }
    for doubt in [
        "the password is hunter2",
        "the password is \"swordfish\"",
        "KEY=AAAA1111",
        "password: correct horse battery",
    ] {
        assert_eq!(comment(doubt).found(), Found::Maybe, "{doubt}");
    }
}

// A value that is no whole placeholder is never let through in silence.
#[test]
fn a_value_that_may_be_a_secret_is_at_least_a_warning() {
    for text in [
        "password: 12345678",
        "password=123456",
        "password: 1234",
        "DB_PASSWORD=20261228",
        "API_TOKEN=20261228",
        "password=$ecretAAAA99zz",
        "password: %Qw9!x7Lp",
        "password: <AAAAzzzz11",
        "password: {AAAAzzzz11",
        "password: [AAAAzzzz11",
        "password: <pw>AAAAzzzz11",
        "password: ${PW}AAAAzzzz11",
        "password: ${PW:-AAAAzzzz11}",
        "password: ...AAAAzzzz11",
        "the password is $ecretAAAA99",
        "the password is 12345678",
        "KEY=AAAAZZZZ",
        "the password is AAAAZZZZ",
        "| password | AAAAZZZZ |",
        "| user | password |\n|---|---|\n| ana | AAAAZZZZ |",
        "postgres://u:AA/A@h",
    ] {
        assert_ne!(comment(text).found(), Found::Nothing, "{text}");
    }
    for whole in [
        "password: <your password>",
        "password=<pw>",
        "token: \"${TOKEN}\"",
        "token: ${{ secrets.GITHUB_TOKEN }}",
        "password: {{ vault.password }}",
        "password: ****",
        "password: ...",
        "| password | <pw> |",
        "tokens: 1200 in, 300 out",
        "| password | REQUIRED |",
        "http://h:8080/a@b",
    ] {
        assert_eq!(comment(whole).found(), Found::Nothing, "{whole}");
    }
}

#[test]
fn code_and_prose_with_the_name_of_a_secret_is_not_refused() {
    for text in [
        "Set `password: string` in the schema.",
        "`password =` alone",
        "let token = lexer.next_token()?;",
        "if (token === undefined)",
        "password_hash = bcrypt.hash(password, 12)",
        "token=abc123 in the fixture is fake",
        "password: { type: \"string\" }",
    ] {
        assert_eq!(comment(text).secret(), None, "{text}");
    }
    // The shape of a service is a secret in the same places.
    for text in [
        "let token = ghp_AAAAAAAAAAAAZZZZ;",
        "token = f.call(\"ghp_AAAAAAAAAAAAZZZZ\")",
        "password: {ghp_AAAAAAAAAAAAZZZZ}",
        "password: <ghp_AAAAAAAAAAAAZZZZ>",
        "token=glpat-AAAAAAAAZZZZ in the fixture is fake",
    ] {
        assert!(comment(text).secret().is_some(), "{text}");
    }
}

#[test]
fn a_secret_in_the_title_counts_and_debug_holds_no_text() {
    let write = pr("ghp_AAAAAAAAAAAAZZZZ", "b");
    assert_eq!(write.secret(), Some("a GitHub token"));
    let debug = format!("{write:?}");
    assert!(!debug.contains("AAAA"), "{debug}");
}

#[test]
fn a_branch_name_in_a_path_is_never_a_query_or_a_placeholder() {
    let argv = branch_argv(&slug(), "feat/a?b#c{owner}%");
    assert_eq!(argv[5], "repos/o/r/branches/feat/a%3Fb%23c%7Bowner%7D%25");
    let argv = ahead_argv(&slug(), "main", "abc");
    assert_eq!(argv[5], "repos/o/r/compare/main...abc?per_page=50");
}

#[test]
fn an_open_pull_request_of_a_fork_is_not_ours() {
    let fork = json!([{"url": "u1", "isCrossRepository": true}]);
    assert_eq!(open_link(&fork), None);
    let both = json!([
        {"url": "u1", "isCrossRepository": true},
        {"url": "u2", "isCrossRepository": false}
    ]);
    assert_eq!(open_link(&both), Some("u2"));
    assert_eq!(open_link(&json!([])), None);
}

#[test]
fn a_reference_with_zeros_before_its_number_is_still_a_mention() {
    let text = "&#064;ana &#x0040;bob &#0000000064;carl &#x000040;dan &amp;#64;eve &#64 fay";
    assert_eq!(mentions(text), ["@ana", "@bob", "@carl", "@dan"]);
}

#[test]
fn the_target_is_read_only_when_it_is_that_number_of_this_repository() {
    let read = |url: &str, pull: bool, state: &str, merged: bool| {
        let json = json!({
            "url": url, "title": "T", "state": state, "pull": pull, "merged": merged,
        });
        read_target(&json, &slug(), 7).map(|t| t.what)
    };
    let issue = "https://github.com/O/r/issues/7";
    let pull = "https://github.com/o/r/pull/7";
    assert_eq!(
        read(issue, false, "open", false).as_deref(),
        Some("issue #7 (open)")
    );
    assert_eq!(
        read(pull, true, "closed", false).as_deref(),
        Some("pull request #7 (closed)")
    );
    assert_eq!(
        read(pull, true, "closed", true).as_deref(),
        Some("pull request #7 (merged)")
    );
    for (url, is_pull) in [
        ("https://github.com/x/y/issues/7", false),
        ("https://github.com/o/r/issues/8", false),
        (issue, true),
    ] {
        assert_eq!(read(url, is_pull, "open", false), None, "{url}");
    }
    assert_eq!(read_target(&json!({}), &slug(), 7), None);
}

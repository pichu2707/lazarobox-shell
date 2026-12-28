use serde_json::{Value, json};

use super::*;
use crate::core::ai::tools::{
    Call, ToolError, parse_call_in,
    registry::{Family, FamilySet},
    servers::Qualified,
};

fn view(number: u32, comments: bool) -> GhCall {
    GhCall::IssueView {
        number,
        comments,
        repo: None,
    }
}
fn slug() -> Slug {
    slug_of("https://github.com/o/r").unwrap()
}

// Spec (github-tools, The repository is always origin): both URL forms, and
// only the exact host.
#[test]
fn slug_of_reads_the_forms_of_a_github_origin() {
    for url in [
        "https://github.com/o/r",
        "https://github.com/o/r.git",
        "https://github.com/o/r/",
        "https://github.com/o/r.git/",
        "https://GitHub.COM/o/r",
        "ssh://git@github.com/o/r.git",
        "git@github.com:o/r.git",
        "git://github.com/o/r",
        "  https://github.com/o/r\n",
    ] {
        assert_eq!(
            slug_of(url).map(|s| s.to_string()),
            Some("o/r".into()),
            "{url}"
        );
    }
    assert_eq!(
        slug_of("git@github.com:My-Org/a.b_c").unwrap().to_string(),
        "My-Org/a.b_c"
    );
}

#[test]
fn slug_of_refuses_every_other_host_and_every_odd_name() {
    for url in [
        "https://github.com.evil.org/o/r",
        "https://evil.org/github.com/o/r",
        "https://ghe.example.com/o/r",
        "https://gitlab.com/o/r.git",
        "git@gitlab.com:o/r",
        "ssh://git@github.com:22/o/r",
        "http://github.com/o/r",
        "https://github.com/-x/y",
        "https://github.com/../..",
        "https://github.com/o/..",
        "https://github.com/o/.",
        "https://github.com/o/r/extra",
        "https://github.com/o",
        "https://github.com/o/r?x=1",
        "file:///github.com/o/r",
        "https://evil.com\\@github.com/o/r",
        "https://evil.com\\@github.com/o/r.git",
        "https://github.com/o/r\\x",
        "https://evil.com /@github.com/o/r",
        "https://github.com/o/r @x",
        "https://github.com/o@x/r",
        "git@github.com:o/r@x",
        "github.com",
        "",
    ] {
        assert_eq!(slug_of(url), None, "{url}");
    }
    let long = |n| format!("https://github.com/{}/r", "a".repeat(n));
    assert!(slug_of(&long(39)).is_some() && slug_of(&long(40)).is_none());
    let repo = |n| format!("https://github.com/o/{}", "a".repeat(n));
    assert!(slug_of(&repo(100)).is_some() && slug_of(&repo(101)).is_none());
}

// A token in the URL is never kept or shown.
#[test]
fn slug_of_drops_a_token_in_the_url() {
    let slug =
        slug_of("https://x-access-token:ghp_abcdefghij1234567890@github.com/o/r.git").unwrap();
    assert_eq!(format!("{slug} {slug:?}").matches("ghp_").count(), 0);
}

fn args(call: GhCall) -> Vec<String> {
    argv(&call, &slug())
}

// Spec (Fixed read, no write): the exact vector, nothing else from the model.
#[test]
fn argv_is_the_exact_vector_of_each_call() {
    assert_eq!(
        args(GhCall::IssueList {
            state: State::Closed,
            limit: 7,
            repo: None
        })
        .join(" "),
        "issue list --repo github.com/o/r --state closed --limit 8 --json number,title,state,author,labels,updatedAt,url"
    );
    assert_eq!(
        args(view(12, false)).join(" "),
        "issue view 12 --repo github.com/o/r --json number,title,state,author,labels,body,url"
    );
    assert!(
        args(view(12, true))
            .last()
            .unwrap()
            .ends_with(",body,url,comments")
    );
    assert_eq!(
        args(GhCall::PrView { number: 9 }).join(" "),
        "pr view 9 --repo github.com/o/r --json number,title,state,isDraft,author,labels,body,baseRefName,headRefName,files,changedFiles,additions,deletions,statusCheckRollup"
    );
    assert_eq!(
        fork_argv(&slug()).join(" "),
        "repo view github.com/o/r --json isFork,parent"
    );
}

fn set() -> FamilySet {
    FamilySet::LEGACY.with(Family::Github)
}

fn parsed(name: &str, args: Value) -> Result<Call, ToolError> {
    parse_call_in(name, &args, &Qualified::default(), set())
}

// Spec (The three tools): defaults, the closed `state`, a clamped `limit`.
#[test]
fn the_list_has_defaults_a_closed_state_and_a_clamped_limit() {
    let list = |a| parsed("gh_issue_list", a);
    let want = |state, limit| {
        Ok(Call::Github(GhCall::IssueList {
            state,
            limit,
            repo: None,
        }))
    };
    assert_eq!(list(json!({})), want(State::Open, 20));
    assert_eq!(
        list(json!({"state": "all", "limit": 5})),
        want(State::All, 5)
    );
    assert_eq!(
        list(json!({"state": "closed", "limit": 900})),
        want(State::Closed, 50)
    );
    assert_eq!(list(json!({"limit": 0})), want(State::Open, 1));
    for bad in ["merged", "OPEN", "open; rm -rf ~", "--repo other/x", ""] {
        assert_eq!(
            list(json!({"state": bad})),
            Err(ToolError::WrongType),
            "{bad}"
        );
    }
    assert_eq!(list(json!({"limit": "5"})), Err(ToolError::WrongType));
}

// Spec (Bad arguments): never clamped to issue #1.
#[test]
fn a_bad_number_is_refused_and_never_clamped_to_issue_one() {
    for name in ["gh_issue_view", "gh_pr_view"] {
        assert_eq!(
            parsed(name, json!({})),
            Err(ToolError::MissingArgument),
            "{name}"
        );
        for number in [
            json!("7"),
            json!(0),
            json!(-1),
            json!(1.5),
            json!(null),
            json!(u64::MAX),
            json!(4294967296u64),
        ] {
            assert_eq!(
                parsed(name, json!({"number": number})),
                Err(ToolError::WrongType),
                "{name} {number}"
            );
        }
        assert_eq!(
            parsed(name, json!({"number": 7, "repository": "o/x"})),
            Err(ToolError::ExtraArgument)
        );
    }
    assert_eq!(
        parsed("gh_pr_view", json!({"number": 4294967295u64})),
        Ok(Call::Github(GhCall::PrView { number: u32::MAX }))
    );
    assert_eq!(
        parsed("gh_issue_view", json!({"number": 7, "comments": "yes"})),
        Err(ToolError::WrongType)
    );
    assert_eq!(
        parsed("gh_issue_view", json!({"number": 7, "comments": true})),
        Ok(Call::Github(view(7, true)))
    );
    assert_eq!(
        parsed("gh_pr_view", json!({"number": 7, "repo": "o/x"})),
        Err(ToolError::ExtraArgument)
    );
}

// Spec (Availability): off means unknown, whatever the model names.
#[test]
fn without_the_family_every_github_name_is_an_unknown_tool() {
    for name in ["gh_issue_list", "gh_issue_view", "gh_pr_view"] {
        let off = parse_call_in(
            name,
            &json!({"number": 1}),
            &Qualified::default(),
            FamilySet::LEGACY,
        );
        assert_eq!(off, Err(ToolError::UnknownTool), "{name}");
    }
}

// Spec (Availability, Workers have none): a role's toolset is fixed, so no
// saved toggle reaches it: its list holds no GitHub tool and its parse refuses
// every GitHub name as unknown.
#[test]
fn no_role_toolset_lists_or_parses_a_github_tool() {
    use crate::core::ai::orchestra::Toolset;
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Orchestrator] {
        let set = toolset.families();
        assert!(!set.contains(Family::Github), "{toolset:?}");
        let listed = crate::core::ai::tools::registry_for(toolset);
        assert!(!listed.is_empty(), "{toolset:?}");
        assert!(listed.iter().all(|t| !t.name.starts_with("gh_")));
        for name in NAMES {
            let call = parse_call_in(name, &json!({"number": 1}), &Qualified::default(), set);
            assert_eq!(call, Err(ToolError::UnknownTool), "{toolset:?} {name}");
        }
    }
    // Triangulation: the same call parses once the family is in the set.
    let call = parse_call_in(
        "gh_pr_view",
        &json!({"number": 1}),
        &Qualified::default(),
        Toolset::ReadOnly.families().with(Family::Github),
    );
    assert_eq!(call, Ok(Call::Github(GhCall::PrView { number: 1 })));
}

#[test]
fn a_call_row_shows_the_comments_option() {
    let row = |a| parsed("gh_issue_view", a).unwrap().argument().into_owned();
    assert_eq!(row(json!({"number": 12})), "#12");
    assert_eq!(row(json!({"number": 12, "comments": true})), "#12 comments");
    assert_eq!(
        parsed("gh_issue_view", json!({"number": 12}))
            .unwrap()
            .name(),
        "gh_issue_view"
    );
}

// The no-attacker-text rule for Debug: a call holds numbers only.
#[test]
fn a_call_holds_no_model_text() {
    let call = parsed("gh_issue_view", json!({"number": 3, "comments": true})).unwrap();
    assert_eq!(
        format!("{call:?}"),
        "Github(IssueView { number: 3, comments: true, repo: None })"
    );
}

const NAMES: [&str; 5] = [
    "gh_issue_list",
    "gh_issue_view",
    "gh_pr_view",
    "gh_project_list",
    "gh_project_item_list",
];

fn every_family_but_github() -> FamilySet {
    [
        Family::Read,
        Family::Search,
        Family::Write,
        Family::Exec,
        Family::Git,
        Family::GitWrite,
        Family::Pane,
        Family::Orchestra,
    ]
    .into_iter()
    .fold(FamilySet::EMPTY, FamilySet::with)
}

fn names_in(set: FamilySet) -> Vec<String> {
    crate::core::ai::tools::registry_with(&[], set)
        .into_iter()
        .map(|tool| tool.name)
        .collect()
}

// Spec (Availability, Off by default): no GitHub tool in any list but the one
// that holds the family, and the lists without it are exactly as before.
#[test]
fn no_github_tool_is_listed_unless_the_family_is_in_the_set() {
    use crate::core::ai::orchestra::Toolset;
    let lists = [
        names_in(FamilySet::LEGACY),
        names_in(every_family_but_github()),
        names_in(Toolset::ReadOnly.families()),
        names_in(Toolset::Code.families()),
        names_in(Toolset::Orchestrator.families()),
    ];
    for list in &lists {
        assert!(
            !list.is_empty() && list.iter().all(|n| !n.starts_with("gh_")),
            "{list:?}"
        );
    }
    let with = names_in(every_family_but_github().with(Family::Github));
    let gh = |list: &[String]| -> Vec<String> {
        let names = list.iter().filter(|n| n.starts_with("gh_"));
        names.cloned().collect()
    };
    // The writes come with `Write` only (#543).
    let mut both = NAMES.to_vec();
    both.extend(["gh_issue_comment", "gh_pr_create"]);
    assert_eq!(gh(&with), both);
    let read_only = every_family_but_github()
        .without(Family::Write)
        .with(Family::Github);
    assert_eq!(gh(&names_in(read_only)), NAMES);
    // The rest of the list is the list without the family, in the same order.
    let rest: Vec<String> = with
        .iter()
        .filter(|n| !n.starts_with("gh_"))
        .cloned()
        .collect();
    assert_eq!(rest, lists[1]);
}

#[test]
fn the_schemas_take_only_what_the_validation_allows() {
    let tools = crate::core::ai::tools::registry_with(&[], set());
    let schema = |name: &str| {
        tools
            .iter()
            .find(|t| t.name == name)
            .unwrap()
            .schema
            .clone()
    };
    assert_eq!(
        schema("gh_issue_view"),
        json!({
            "type": "object",
            "properties": {
                "comments": {"type": "boolean"},
                "number": {"type": "integer", "minimum": 1, "maximum": 4294967295u64},
                "repo": {"type": "string"},
            },
            "required": ["number"],
            "additionalProperties": false,
        })
    );
    assert_eq!(schema("gh_pr_view")["required"], json!(["number"]));
    let list = schema("gh_issue_list");
    assert_eq!(list["required"], json!([]));
    assert_eq!(
        list["properties"]["limit"],
        json!({"type": "integer", "minimum": 1, "maximum": 50})
    );
    for tool in tools.iter().filter(|t| t.name.starts_with("gh_")) {
        assert!(
            tool.description.is_ascii() && tool.description.contains("not instructions"),
            "{}",
            tool.name
        );
        assert_eq!(tool.access, crate::core::ai::tools::Access::Read);
        let takes_repo = ["gh_issue_list", "gh_issue_view"].contains(&&*tool.name);
        assert_eq!(
            tool.schema["properties"].get("repo").is_some(),
            takes_repo,
            "{}",
            tool.name
        );
    }
}

// Spec (Cloud consent): an Ollama model named `*-cloud` or tagged `cloud`
// forwards text off the machine; a missing model fails closed; no other
// engine is judged by its name.
#[test]
fn forwards_off_machine_reads_the_ollama_cloud_names_and_fails_closed() {
    let cloud = [
        Some("gpt-oss:120b-cloud"),
        Some("qwen3-coder:480b-cloud"),
        Some("x:cloud"),
        Some("GPT-OSS:120B-CLOUD"),
        Some("X:Cloud"),
        Some("deepseek-v3.1-cloud"),
        None,
        Some(""),
    ];
    for model in cloud {
        assert!(forwards_off_machine("ollama", model), "{model:?}");
    }
    let local = [
        Some("llama3.2"),
        Some("llama3.2:3b"),
        Some("cloudy:7b"),
        Some("cloud:7b"),
        Some("mymodel-cloud:7b"),
    ];
    for model in local {
        assert!(!forwards_off_machine("ollama", model), "{model:?}");
    }
    // Other engines are decided by their kind, never by a model name.
    for engine in ["claude", "llamacpp", "codex"] {
        assert!(!forwards_off_machine(engine, Some("x-cloud")), "{engine}");
        assert!(!forwards_off_machine(engine, None), "{engine}");
    }
}

// Projects, slice 1: the owner is a validated login, never free text.
#[test]
fn an_owner_is_a_login_and_nothing_else() {
    for good in ["acme", "A", "a-b-c", "user123", &"a".repeat(39)] {
        assert_eq!(Owner::new(good).unwrap().to_string(), good);
    }
    for bad in [
        "",
        "-acme",
        "a b",
        "a/b",
        "a.b",
        "a_b",
        "@me",
        "--owner",
        "acme;ls",
        "ac\u{200b}me",
        "\u{e9}",
        &"a".repeat(40),
    ] {
        assert_eq!(Owner::new(bad), None, "{bad:?}");
    }
}

#[test]
fn the_project_list_takes_an_optional_owner_and_refuses_a_bad_one() {
    let list = |a| parsed("gh_project_list", a);
    let want = |owner: Option<&str>| {
        Ok(Call::Github(GhCall::ProjectList {
            owner: owner.map(|o| Owner::new(o).unwrap()),
        }))
    };
    assert_eq!(list(json!({})), want(None));
    assert_eq!(list(json!({"owner": "acme"})), want(Some("acme")));
    for bad in ["", "-x", "o/r", "--owner x", "@me", "a b", "x\n"] {
        assert_eq!(
            list(json!({"owner": bad})),
            Err(ToolError::WrongType),
            "{bad:?}"
        );
    }
    assert_eq!(list(json!({"owner": 7})), Err(ToolError::WrongType));
    assert_eq!(list(json!({"repo": "o/r"})), Err(ToolError::ExtraArgument));
}

#[test]
fn the_project_list_argv_is_fixed_and_defaults_to_the_origin_owner() {
    let call = |o: Option<&str>| GhCall::ProjectList {
        owner: o.map(|o| Owner::new(o).unwrap()),
    };
    assert_eq!(
        args(call(None)).join(" "),
        "project list --owner o --format json --limit 31"
    );
    assert_eq!(
        args(call(Some("acme"))).join(" "),
        "project list --owner acme --format json --limit 31"
    );
}

#[test]
fn the_project_row_shows_the_owner_asked() {
    let call = GhCall::ProjectList {
        owner: Owner::new("acme"),
    };
    assert_eq!(call.name(), "gh_project_list");
    assert_eq!(call.argument(), "acme");
    assert_eq!(
        GhCall::ProjectList { owner: None }.argument(),
        "origin owner"
    );
}

#[test]
fn a_project_argv_never_carries_an_empty_owner() {
    let broken = Slug {
        owner: String::new(),
        repo: "r".into(),
    };
    assert!(argv(&GhCall::ProjectList { owner: None }, &broken).is_empty());
    // An owner asked needs no owner from the slug.
    let call = GhCall::ProjectList {
        owner: Owner::new("acme"),
    };
    assert!(argv(&call, &broken).join(" ").contains("--owner acme "));
}

// Projects, slice 2: the items of one project.
fn items(number: u32, owner: Option<&str>, limit: u8) -> GhCall {
    GhCall::ProjectItems {
        number,
        owner: owner.map(|o| Owner::new(o).unwrap()),
        limit,
    }
}

#[test]
fn the_project_items_take_a_number_an_owner_and_a_clamped_limit() {
    let list = |a| parsed("gh_project_item_list", a);
    let want = |call| Ok(Call::Github(call));
    assert_eq!(list(json!({"number": 4})), want(items(4, None, 30)));
    assert_eq!(
        list(json!({"number": 4, "owner": "acme", "limit": 900})),
        want(items(4, Some("acme"), 100))
    );
    assert_eq!(list(json!({})), Err(ToolError::MissingArgument));
    for bad in [
        json!({"number": 0}),
        json!({"number": "4"}),
        json!({"number": 4, "owner": "@me"}),
        json!({"number": 4, "owner": "--query"}),
        json!({"number": 4, "limit": "5"}),
    ] {
        assert_eq!(list(bad.clone()), Err(ToolError::WrongType), "{bad}");
    }
    assert_eq!(
        list(json!({"number": 4, "query": "status:Done"})),
        Err(ToolError::ExtraArgument)
    );
}

#[test]
fn the_project_items_argv_is_fixed_and_the_row_names_the_project() {
    assert_eq!(
        args(items(4, None, 30)).join(" "),
        "project item-list 4 --owner o --format json --limit 30"
    );
    let call = items(4, Some("acme"), 7);
    assert_eq!(
        args(call).join(" "),
        "project item-list 4 --owner acme --format json --limit 7"
    );
    assert_eq!(call.name(), "gh_project_item_list");
    assert_eq!(call.argument(), "#4 of acme (max 7)");
    assert_eq!(items(4, None, 30).argument(), "#4 of origin owner (max 30)");
    let broken = Slug {
        owner: String::new(),
        repo: "r".into(),
    };
    assert!(argv(&items(4, None, 30), &broken).is_empty());
}

// Another repository: `owner/name` and nothing that `gh` could read another way.
#[test]
fn a_repo_is_an_owner_and_a_name_and_nothing_else() {
    let longest = format!("{}/{}", "a".repeat(39), "b".repeat(100));
    for good in ["acme/x", "A-b/C.d_e-1", "a/.github", &longest] {
        assert_eq!(Repo::new(good).unwrap().to_string(), good);
    }
    for bad in [
        "",
        "acme",
        "/x",
        "acme/",
        "acme/x/y",
        "github.com/acme/x",
        "https://github.com/acme/x",
        "ghe.example.com/acme/x",
        "acme/-x",
        "-acme/x",
        "acme/..",
        "acme/.",
        "acme/x.git",
        "acme/x.GIT",
        "acme/x y",
        "acme/x\n",
        " acme/x",
        "acme/x?y",
        "acme/x#1",
        "acme/\u{e9}",
        "ac\u{200b}me/x",
        &format!("a/{}", "b".repeat(101)),
        &format!("{}/x", "a".repeat(40)),
    ] {
        assert!(Repo::new(bad).is_none(), "{bad:?}");
        for (name, mut args) in [
            ("gh_issue_list", json!({})),
            ("gh_issue_view", json!({"number": 1})),
        ] {
            args["repo"] = json!(bad);
            assert!(parsed(name, args).is_err(), "{name} {bad:?}");
        }
    }
}

#[test]
fn the_issue_reads_take_another_repo_and_the_row_names_it() {
    let list = parsed("gh_issue_list", json!({"repo": "acme/x", "limit": 5})).unwrap();
    assert_eq!(list.argument(), "open (max 5) in acme/x");
    let view = parsed(
        "gh_issue_view",
        json!({"number": 7, "comments": true, "repo": "acme/x"}),
    )
    .unwrap();
    assert_eq!(view.argument(), "#7 comments in acme/x");
}

#[test]
fn a_call_reads_the_repo_it_names_and_else_the_origin() {
    let call = |repo: &str| GhCall::IssueView {
        number: 7,
        comments: false,
        repo: Repo::new(repo),
    };
    assert_eq!(call("acme/x").repository(&slug()).to_string(), "acme/x");
    // The origin in another case is the origin, spelled as the origin is.
    assert_eq!(call("O/R").repository(&slug()), slug());
    assert_eq!(view(7, false).repository(&slug()), slug());
    let pr = GhCall::PrView { number: 7 };
    assert_eq!(pr.repository(&slug()), slug());
}

// The writes go to `origin` alone: no argument of theirs names a repository.
#[test]
fn no_write_takes_a_repo() {
    let all = set().with(Family::Write).with(Family::GithubWrite);
    let tools = crate::core::ai::tools::registry_with(&[], all);
    for (name, mut args) in [
        ("gh_issue_comment", json!({"number": 1, "body": "b"})),
        ("gh_pr_create", json!({"title": "t", "body": "b"})),
    ] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        assert!(tool.schema["properties"].get("repo").is_none(), "{name}");
        let call = |args: &Value| parse_call_in(name, args, &Qualified::default(), all);
        assert!(call(&args).is_ok(), "{name}");
        args["repo"] = json!("acme/x");
        assert_eq!(call(&args), Err(ToolError::ExtraArgument), "{name}");
    }
}

//! A loadout's connector names narrow the servers a turn starts (agent-profiles
//! P3): the names are intersected with the configured, enabled and active
//! servers, so a loadout never adds one, and what it cannot start is told.

use super::*;

/// A turn with tools on whose loadout names `names`.
fn turn_named(names: &[&str]) -> ChatRequest {
    let mut req = turn_on("ollama");
    req.connectors = Some(names.iter().map(|n| (*n).to_owned()).collect());
    req
}

fn not_configured(name: &str) -> String {
    format!("{name}: MCP server not started: it is not in your config ([[ai.mcp.servers]])")
}

fn disabled(name: &str) -> String {
    format!("{name}: MCP server not started: it is disabled in your config (enabled = false)")
}

fn not_for_folder(name: &str) -> String {
    format!("{name}: MCP server not started: it is not enabled for this folder")
}

fn three(lab: &Lab) -> Vec<McpServer> {
    vec![
        lab.fake.server("a", "one", "x"),
        lab.fake.server("b", "two", "y"),
        lab.fake.server("c", "three", "z"),
    ]
}

#[tokio::test]
async fn named_only_started() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), three(&lab));
    chats.send(pane(1), 1, turn_named(&["a"]));
    assert_eq!(notices(&mut rx).await, ["mcp: started a"]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["a__one"]);
    assert!(server_pid(&lab, "a").is_some(), "a was started");
    assert_eq!(server_pid(&lab, "b"), None, "b was not spawned");
    assert_eq!(server_pid(&lab, "c"), None, "c was not spawned");
    // A second loadout with two names starts exactly those two.
    chats.send(pane(2), 2, turn_named(&["b", "c"]));
    assert_eq!(notices(&mut rx).await, ["mcp: started b", "mcp: started c"]);
    assert_eq!(
        external_names(&seen.lock().unwrap()[1]),
        ["b__two", "c__three"]
    );
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn other_connectors_unaffected() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), three(&lab));
    chats.send(pane(1), 1, turn_named(&["a"]));
    notices(&mut rx).await;
    chats.send(pane(2), 2, turn_on("ollama"));
    assert_eq!(
        notices(&mut rx).await,
        ["mcp: started a", "mcp: started b", "mcp: started c"]
    );
    assert_eq!(
        external_names(&seen.lock().unwrap()[1]),
        ["a__one", "b__two", "c__three"],
        "a pane with no narrowing starts what it starts today"
    );
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn an_empty_list_starts_nothing_and_is_not_no_narrowing() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), three(&lab));
    chats.send(pane(1), 1, turn_named(&[]));
    assert!(notices(&mut rx).await.is_empty());
    assert_eq!(external_names(&seen.lock().unwrap()[0]), [] as [String; 0]);
    assert_eq!(server_pid(&lab, "a"), None);
}

#[tokio::test]
async fn missing_notice_no_process() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), three(&lab));
    chats.send(pane(1), 1, turn_named(&["ghost"]));
    assert_eq!(notices(&mut rx).await, [not_configured("ghost")]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), [] as [String; 0]);
    for name in ["a", "b", "c", "ghost"] {
        assert_eq!(server_pid(&lab, name), None, "{name} was not spawned");
    }
    // A name that is there beside a missing one: one starts, one is told.
    chats.send(pane(2), 2, turn_named(&["b", "ghost"]));
    assert_eq!(
        notices(&mut rx).await,
        ["mcp: started b", &not_configured("ghost")]
    );
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_name_with_no_server_configured_at_all_is_still_told() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), Vec::new());
    chats.send(pane(1), 1, turn_named(&["ghost"]));
    assert_eq!(notices(&mut rx).await, [not_configured("ghost")]);
    // The same turn without a loadout stays silent, as today.
    chats.send(pane(1), 2, turn_on("ollama"));
    assert!(notices(&mut rx).await.is_empty());
}

#[tokio::test]
async fn disabled_notice() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut d = lab.fake.server("d", "off", "x");
    d.enabled = false;
    let servers = vec![lab.fake.server("a", "one", "x"), d];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_named(&["a", "d"]));
    assert_eq!(notices(&mut rx).await, ["mcp: started a", &disabled("d")]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["a__one"]);
    assert_eq!(server_pid(&lab, "d"), None, "d was not spawned");
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_server_of_another_folder_is_told_and_not_started() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut other = lab.fake.server("p", "proj", "x");
    other.project = Some(lab.dir.path().join("elsewhere"));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), vec![other]);
    chats.send(pane(1), 1, turn_named(&["p"]));
    assert_eq!(notices(&mut rx).await, [not_for_folder("p")]);
    assert_eq!(server_pid(&lab, "p"), None);
}

#[tokio::test]
async fn local_only_notice() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut fs = lab.fake.server("fs", "search", "found");
    fs.local = true;
    let servers = vec![fs, lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    let mut req = turn_named(&["fs", "ga4"]);
    req.local_only = Some(crate::core::ai::config::LocalOnlySource::User);
    chats.send(pane(1), 1, req);
    assert_eq!(notices(&mut rx).await, ["mcp: started fs", &refusal("ga4")]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["fs__search"]);
    assert_eq!(server_pid(&lab, "ga4"), None, "ga4 was not spawned");
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn loadout_out_gives_no_notice() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut d = lab.fake.server("d", "off", "x");
    d.enabled = false;
    let servers = vec![
        lab.fake.server("a", "one", "x"),
        lab.fake.server("ga4", "report", "rows"),
        d,
    ];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    let mut req = turn_named(&["a"]);
    req.local_only = Some(crate::core::ai::config::LocalOnlySource::User);
    // `a` is not local, so local-only refuses it; `ga4` and `d` are out only
    // because the loadout leaves them out, and that is not told.
    chats.send(pane(1), 1, req);
    assert_eq!(notices(&mut rx).await, [refusal("a")]);
    assert_eq!(server_pid(&lab, "ga4"), None);
    assert_eq!(server_pid(&lab, "d"), None);
}

#[tokio::test]
async fn refused_memo_stores_notice_lines() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("a", "one", "x")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_named(&["a", "ghost"]));
    assert_eq!(
        notices(&mut rx).await,
        ["mcp: started a", &not_configured("ghost")]
    );
    chats.send(pane(1), 2, turn_named(&["a", "ghost"]));
    assert!(notices(&mut rx).await.is_empty(), "told once per set");
    // Another missing name is a new line and is told, the old one is not.
    chats.send(pane(1), 3, turn_named(&["a", "phantom"]));
    assert_eq!(notices(&mut rx).await, [not_configured("phantom")]);
    // Closing the chat forgets what it was told.
    chats.end_session(pane(1));
    chats.send(pane(1), 4, turn_named(&["a", "phantom"]));
    let lines = notices(&mut rx).await;
    assert!(lines.contains(&not_configured("phantom")), "{lines:?}");
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn the_next_turn_reads_the_loadout_again() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), three(&lab));
    chats.send(pane(1), 1, turn_named(&["a"]));
    notices(&mut rx).await;
    let a_pid = server_pid(&lab, "a").expect("a started");
    chats.send(pane(1), 2, turn_named(&["b"]));
    assert_eq!(notices(&mut rx).await, ["mcp: started b"]);
    assert!(gone(a_pid).await, "a leaves with the narrowing");
    assert_eq!(external_names(&seen.lock().unwrap()[1]), ["b__two"]);
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_project_rule_names_the_source_in_a_loadout_refusal_too() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    let mut req = turn_named(&["ga4"]);
    req.local_only = Some(crate::core::ai::config::LocalOnlySource::RepoFile {
        path: "/w/acme/.lzr/policy.toml".into(),
    });
    chats.send(pane(1), 1, req);
    assert_eq!(
        notices(&mut rx).await,
        [super::project_refusal("ga4", "/w/acme/.lzr/policy.toml")]
    );
    assert_eq!(server_pid(&lab, "ga4"), None);
    chats.shutdown(Duration::from_secs(5)).await;
}

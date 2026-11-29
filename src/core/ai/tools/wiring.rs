//! How an engine is told about the lazarobox tools. Pure: renderers of what
//! goes into a CLI's argv, environment and config file. Which engines get it
//! is decided elsewhere (`MCP_VERIFIED`); the runtime writes the file and
//! starts the process.

use std::{fmt, path::Path, path::PathBuf, sync::Arc};

use serde_json::json;

/// The name the engine knows the server by; its tools read `mcp__lazarobox__*`.
pub const SERVER: &str = "lazarobox";
/// The prefix of every tool name claude shows for this server.
pub const CLAUDE_TOOL_PREFIX: &str = "mcp__lazarobox__";
/// How long claude waits for one MCP call, in ms: a call may wait for the
/// user's `y` (D13).
const CLAUDE_TOOL_TIMEOUT_MS: &str = "900000";
/// The shim's subcommand and the variable it reads its token from (the same
/// as `runtime::mcp::shim`, which a test pins).
pub const SUBCOMMAND: &str = "__mcp-serve";
pub const TOKEN_ENV: &str = "LAZAROBOX_MCP_TOKEN";

/// A secret that never prints.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: &str) -> Self {
        Secret(text.to_owned())
    }

    /// The text, for the one place that writes it to the engine's config.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// How a turn ends its session early: the engine's adapter calls it when the
/// turn runs as text after all (no jail, a layout the jail refuses, no shim
/// program), so the socket and token do not stay live for nothing. It does
/// nothing when the session is already over or was replaced. Equality ignores
/// it.
#[derive(Clone)]
pub struct Unwire(Option<Arc<dyn Fn() + Send + Sync>>);

impl Unwire {
    /// A session nobody needs to end.
    pub fn none() -> Self {
        Self(None)
    }

    pub fn new(end: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(end)))
    }

    pub fn call(&self) {
        if let Some(end) = &self.0 {
            end();
        }
    }
}

impl fmt::Debug for Unwire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Unwire")
    }
}

impl PartialEq for Unwire {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Unwire {}

/// The session a turn's engine connects to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct McpWire {
    pub socket: PathBuf,
    pub token: Secret,
    pub unwire: Unwire,
    /// The turn is an orchestrator's coordinator: without its tools it cannot
    /// do its job, so it ends instead of running as text. A plain chat and a
    /// worker turn are not: they go on as text with a notice.
    pub coordinator: bool,
}

/// What claude gets for one turn with tools.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeWiring {
    /// The content of the config file (it holds the token: write it 0600).
    pub config: String,
    /// Appended to the argv, in the `--flag=value` form: both flags are
    /// variadic in claude, so a separate value would swallow what follows.
    pub args: Vec<String>,
    /// Flags of the text-only argv this wiring replaces: the first match of
    /// each is removed before `args` are appended.
    pub drops: Vec<&'static str>,
    pub env: Vec<(&'static str, &'static str)>,
}

impl fmt::Debug for ClaudeWiring {
    /// The config holds the token, so it never prints.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaudeWiring")
            .field("config", &"(..)")
            .field("args", &self.args)
            .field("drops", &self.drops)
            .field("env", &self.env)
            .finish()
    }
}

/// The wiring for claude: the stdio server entry (the token goes only in its
/// `env`, never argv), the flags that load it and allow its tools, and the
/// call timeout. `None` when a path is not UTF-8.
pub fn claude(shim: &Path, config: &Path, wire: &McpWire) -> Option<ClaudeWiring> {
    let doc = json!({"mcpServers": {SERVER: {
        "type": "stdio",
        "command": shim.to_str()?,
        "args": [SUBCOMMAND, wire.socket.to_str()?],
        "env": {TOKEN_ENV: wire.token.reveal()},
    }}});
    Some(ClaudeWiring {
        config: serde_json::to_string_pretty(&doc).ok()?,
        args: vec![
            format!("--mcp-config={}", config.to_str()?),
            format!("--allowedTools=mcp__{SERVER}"),
            // Empty: no settings file of the user's is read, and, unlike
            // --safe-mode, our MCP server still loads.
            "--setting-sources=".to_owned(),
        ],
        drops: vec!["--safe-mode"],
        env: vec![("MCP_TOOL_TIMEOUT", CLAUDE_TOOL_TIMEOUT_MS)],
    })
}

/// What codex gets for one turn with tools: `-c` overrides for the server
/// entry, and the one variable its own process env must hold.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CodexWiring {
    pub args: Vec<String>,
    /// The token's variable and value. `Secret` never prints, so the derived
    /// `Debug` is safe.
    pub env: Vec<(&'static str, Secret)>,
}

/// How long codex waits for one MCP call, in seconds: a call may wait for the
/// user's `y` (D13).
const CODEX_TOOL_TIMEOUT_SEC: u32 = 900;
/// How long codex waits for the shim to start, in seconds.
const CODEX_STARTUP_TIMEOUT_SEC: u32 = 20;

/// A TOML basic string, escaped by the toml crate.
fn toml_string(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// The wiring for codex: `-c mcp_servers.lazarobox.*` overrides (the value is
/// TOML). The token is NOT in them: argv is visible in `ps`. `env_vars` names
/// the variable, and codex forwards it from its own process env, where the
/// runtime sets it. `None` when a path is not UTF-8.
pub fn codex(shim: &Path, wire: &McpWire) -> Option<CodexWiring> {
    let key = |name: &str| format!("mcp_servers.{SERVER}.{name}");
    let pairs = [
        ("command", toml_string(shim.to_str()?)),
        (
            "args",
            format!(
                "[{}, {}]",
                toml_string(SUBCOMMAND),
                toml_string(wire.socket.to_str()?)
            ),
        ),
        ("env_vars", format!("[{}]", toml_string(TOKEN_ENV))),
        ("tool_timeout_sec", CODEX_TOOL_TIMEOUT_SEC.to_string()),
        ("startup_timeout_sec", CODEX_STARTUP_TIMEOUT_SEC.to_string()),
        // `codex exec` runs with approval policy `never` and our tools have no
        // MCP annotations, so codex would deny every call itself. lazarobox
        // is the approval authority: each call still goes through the shim
        // and the host's own ask (`default_tools_approval_mode`: present since codex ~0.125, checked on
        // 0.162.1).
        ("default_tools_approval_mode", toml_string("approve")),
    ];
    Some(CodexWiring {
        args: pairs
            .into_iter()
            .flat_map(|(name, value)| ["-c".to_owned(), format!("{}={value}", key(name))])
            .collect(),
        env: vec![(TOKEN_ENV, wire.token.clone())],
    })
}

/// The prefix of every tool name gemini shows for this server: its fully
/// qualified name is `mcp_{server}_{tool}` (gemini 0.63.0 docs).
///
/// The real gate on which server a call came from is the policy rule (its
/// exact `mcpName`); the decoder's prefix check is defence in depth.
pub const GEMINI_TOOL_PREFIX: &str = "mcp_lazarobox_";

/// The built-ins a gemini route serves under another name: `(ours, served)`.
///
/// gemini 0.63.0 hides an MCP tool when its bare name (the part after
/// `mcp_{server}_`) is in the set of tools the policy denies, and the deny-all
/// policy of a chat names gemini's own `read_file`, `write_file` and `glob`.
/// Our tools of those names were dropped from the list; under other names they are
/// kept, and gemini's built-ins stay denied. Other engines keep the names.
pub const GEMINI_RENAMES: &[(&str, &str)] = &[
    ("read_file", "read_text_file"),
    ("write_file", "write_text_file"),
    ("glob", "glob_files"),
];

/// `text` with the names of renamed tools replaced by the names served, where
/// the word names the tool: a whole identifier (`my_write_file` is not it).
/// A name that is also an English word (`glob`) counts only quoted as code
/// (`` `glob` ``) or after `call `, `use ` or `with `, so "a glob pattern"
/// stays. Meant for lazarobox's own texts, never for a file's or a user
/// server's.
pub fn rename_tool_words(renames: &[(&str, &str)], text: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = text.to_owned();
    for (from, to) in renames {
        let plain = !from.contains('_');
        let mut done = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(at) = rest.find(from) {
            let (head, tail) = rest.split_at(at);
            let after = &tail[from.len()..];
            let mut hit = !head.ends_with(word) && !after.starts_with(word);
            if hit && plain {
                hit = (head.ends_with('`') && after.starts_with('`'))
                    || ["call ", "use ", "with "].iter().any(|p| head.ends_with(p));
            }
            done.push_str(head);
            done.push_str(if hit { to } else { from });
            rest = after;
        }
        done.push_str(rest);
        out = done;
    }
    out
}

/// The value of the shim's `--names=` argument that asks for
/// [`GEMINI_RENAMES`].
pub const NAMES_GEMINI: &str = "gemini";

/// Whether a path survives gemini's reading of `--policy` and `--admin-policy`
/// values, which it splits on `,` and trims per part: a comma or edge
/// whitespace would make it load a different path (`/home/u/a,b` loads
/// `/home/u/a`).
pub fn policy_flag_safe(path: &str) -> bool {
    !path.contains(',') && path.trim() == path
}

/// What gemini gets for one turn with tools.
#[derive(Clone, PartialEq, Eq)]
pub struct GeminiWiring {
    /// The workspace `settings.json` (it holds the token: write it 0600).
    pub settings: String,
    /// The policy file that lets the server's tools through (admin tier).
    pub policy: String,
    /// Appended to the argv, in the `--flag=value` form: both flags are
    /// variadic in gemini, so a separate value would swallow what follows.
    pub args: Vec<String>,
}

impl fmt::Debug for GeminiWiring {
    /// The settings hold the token, so they never print.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiWiring")
            .field("settings", &"(..)")
            .field("policy", &self.policy)
            .field("args", &self.args)
            .finish()
    }
}

/// How long gemini waits for one MCP call, in ms: a call may wait for the
/// user's `y` (D13).
const GEMINI_TOOL_TIMEOUT_MS: u32 = 900_000;

/// The wiring for gemini: the workspace `settings.json` with the stdio server
/// entry (the token goes only in its `env`, never argv; `trust` skips gemini's
/// own confirmation, because the host asks the user), the flag that allows
/// the server, and an admin-tier policy rule that allows its tools. The
/// text-only policy (a deny-all at 999 of the user tier) stays loaded; the
/// admin tier outranks it by gemini's tier table, which a priority inside one
/// file never could (0 to 999). `None` when a path is not UTF-8, when the
/// policy path would be split or trimmed by gemini (see [`policy_flag_safe`]),
/// or when the shim or socket path holds a `$` (gemini expands `$VAR` in the
/// strings of its settings).
pub fn gemini(shim: &Path, policy: &Path, wire: &McpWire) -> Option<GeminiWiring> {
    let (shim, socket) = (shim.to_str()?, wire.socket.to_str()?);
    if !policy_flag_safe(policy.to_str()?) || shim.contains('$') || socket.contains('$') {
        return None;
    }
    // The folder is trusted (the turn sets the env var), which would also
    // load what sits above it: this switches off what a setting can (gemini
    // 0.63.0 schema). Workspace policies are off in that build; a
    // `.gemini/.env` above the folder has no setting.
    let doc = json!({
        "mcpServers": {SERVER: {
            "command": shim,
            "args": [SUBCOMMAND, socket, format!("--names={NAMES_GEMINI}")],
            "env": {TOKEN_ENV: wire.token.reveal()},
            "timeout": GEMINI_TOOL_TIMEOUT_MS,
            "trust": true,
        }},
        "advanced": {"ignoreLocalEnv": true},
        // An empty list stops the GEMINI.md walk upwards from the folder.
        "context": {"memoryBoundaryMarkers": []},
        "hooksConfig": {"enabled": false},
        "skills": {"enabled": false},
    });
    Some(GeminiWiring {
        settings: serde_json::to_string_pretty(&doc).ok()?,
        policy: format!(
            "[[rule]]\nmcpName = {}\ntoolName = \"*\"\ndecision = \"allow\"\npriority = 999\n",
            toml_string(SERVER)
        ),
        args: vec![
            format!("--allowed-mcp-server-names={SERVER}"),
            format!("--admin-policy={}", policy.to_str()?),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire() -> McpWire {
        McpWire {
            socket: PathBuf::from("/run/user/1000/lazarobox/s-42-1.sock"),
            token: Secret::new("0123456789abcdef0123456789abcdef"),
            unwire: Unwire::none(),
            coordinator: false,
        }
    }

    fn wiring() -> ClaudeWiring {
        claude(
            Path::new("/opt/lb/bin/lazarobox-shell"),
            Path::new("/data/lazarobox/cli-tmp/42-7/mcp.json"),
            &wire(),
        )
        .unwrap()
    }

    #[test]
    fn the_claude_wiring_snapshot() {
        let w = wiring();
        let env: Vec<String> = w.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let text = format!(
            "argv: {}\ndrops: {}\nenv: {}\nmcp.json:\n{}\n",
            w.args.join(" "),
            w.drops.join(" "),
            env.join(" "),
            w.config
        );
        insta::assert_snapshot!("claude_wiring", text);
    }

    #[test]
    fn the_token_is_only_in_the_config_env_entry() {
        let w = wiring();
        let token = wire().token.reveal().to_owned();
        assert!(w.config.contains(&token));
        let doc: serde_json::Value = serde_json::from_str(&w.config).unwrap();
        assert_eq!(doc["mcpServers"][SERVER]["env"][TOKEN_ENV], token);
        assert_eq!(doc["mcpServers"][SERVER]["args"][0], SUBCOMMAND);
        assert!(!w.args.iter().any(|a| a.contains(&token)));
        assert!(
            !w.env
                .iter()
                .any(|(k, v)| k.contains(&token) || v.contains(&token))
        );
        assert!(!format!("{:?}", wire()).contains(&token), "Debug hides it");
    }

    #[test]
    fn a_wired_turn_trades_safe_mode_for_an_empty_setting_sources() {
        // --safe-mode disables MCP servers (claude 2.1.302, checked with a
        // real server); an empty --setting-sources keeps the user's settings
        // out and lets ours load.
        let w = wiring();
        assert_eq!(w.drops, ["--safe-mode"]);
        assert!(w.args.iter().any(|a| a == "--setting-sources="), "{w:?}");
    }

    #[test]
    fn the_claude_wiring_never_prints_its_config() {
        let w = wiring();
        let token = wire().token.reveal().to_owned();
        let text = format!("{w:?}");
        assert!(!text.contains(&token), "{text}");
        assert!(text.contains("--allowedTools=mcp__lazarobox"), "{text}");
    }

    #[test]
    fn variadic_flags_use_the_equals_form_so_nothing_after_them_is_swallowed() {
        for arg in wiring().args {
            assert!(arg.starts_with("--") && arg.contains('='), "{arg}");
        }
    }

    #[test]
    fn a_path_that_is_not_utf8_gives_no_wiring() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert!(claude(odd, Path::new("/c"), &wire()).is_none());
    }

    fn codex_wiring() -> CodexWiring {
        codex(Path::new("/opt/lb/bin/lazarobox-shell"), &wire()).unwrap()
    }

    #[test]
    fn the_codex_wiring_snapshot() {
        let w = codex_wiring();
        let env: Vec<String> = w
            .env
            .iter()
            .map(|(k, v)| format!("{k}=<{} bytes>", v.reveal().len()))
            .collect();
        let text = format!("argv: {}\nenv: {}\n", w.args.join(" "), env.join(" "));
        insta::assert_snapshot!("codex_wiring", text);
    }

    #[test]
    fn the_codex_token_is_only_in_the_env_never_argv_or_debug() {
        let w = codex_wiring();
        let token = wire().token.reveal().to_owned();
        assert_eq!(w.env.len(), 1);
        assert_eq!(w.env[0].0, TOKEN_ENV);
        assert_eq!(w.env[0].1.reveal(), token);
        assert!(!w.args.iter().any(|a| a.contains(&token)), "{:?}", w.args);
        // The variable is named in `env_vars`, so codex forwards it.
        assert!(
            w.args
                .contains(&format!("mcp_servers.lazarobox.env_vars=[\"{TOKEN_ENV}\"]"))
        );
        assert!(!format!("{w:?}").contains(&token), "{w:?}");
    }

    // codex exec runs with approval policy never, and our tools carry no MCP
    // annotations: without this codex denies every call itself ("approval
    // policy is never") and none reaches lazarobox's own ask.
    #[test]
    fn codex_leaves_the_approval_of_our_tools_to_lazarobox() {
        let w = codex_wiring();
        assert!(
            w.args.contains(
                &"mcp_servers.lazarobox.default_tools_approval_mode=\"approve\"".to_owned()
            ),
            "{:?}",
            w.args
        );
    }

    #[test]
    fn the_codex_approval_key_is_set_only_for_our_server() {
        let w = codex_wiring();
        let hits: Vec<&String> = w
            .args
            .iter()
            .filter(|a| a.contains("default_tools_approval_mode"))
            .collect();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].starts_with("mcp_servers.lazarobox."), "{hits:?}");
        // No global or other-server form of the key.
        assert!(
            w.args
                .iter()
                .all(|a| !a.starts_with("default_tools_approval_mode")
                    && !a.starts_with("approval_policy"))
        );
    }

    #[test]
    fn a_codex_value_is_a_toml_string_even_for_an_odd_path() {
        let w = codex(Path::new("/a \"b\"/c\\d\te"), &wire()).unwrap();
        let command = w
            .args
            .iter()
            .find_map(|a| a.strip_prefix("mcp_servers.lazarobox.command="))
            .unwrap();
        let parsed: toml::Value = toml::from_str(&format!("v = {command}")).unwrap();
        assert_eq!(parsed["v"].as_str(), Some("/a \"b\"/c\\d\te"));
    }

    #[test]
    fn a_codex_path_that_is_not_utf8_gives_no_wiring() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert!(codex(odd, &wire()).is_none());
    }

    fn gemini_wiring() -> GeminiWiring {
        gemini(
            Path::new("/opt/lb/bin/lazarobox-shell"),
            Path::new("/data/lazarobox/cli-tmp/42-7/gemini-mcp-policy.toml"),
            &wire(),
        )
        .unwrap()
    }

    #[test]
    fn the_gemini_wiring_snapshot() {
        let w = gemini_wiring();
        let text = format!(
            "argv: {}\nsettings.json:\n{}\npolicy:\n{}",
            w.args.join(" "),
            w.settings,
            w.policy
        );
        insta::assert_snapshot!("gemini_wiring", text);
    }

    #[test]
    fn the_gemini_shim_asks_for_the_names_gemini_does_not_hide() {
        let doc: serde_json::Value = serde_json::from_str(&gemini_wiring().settings).unwrap();
        assert_eq!(
            doc["mcpServers"][SERVER]["args"][2],
            format!("--names={NAMES_GEMINI}")
        );
    }

    /// The tool names of gemini 0.63.0 (`*_TOOL_NAME` in its bundle). It hides
    /// an MCP tool whose bare name is one of these and is denied by policy.
    const GEMINI_BUILT_INS: &[&str] = &[
        "activate_skill",
        "ask_user",
        "browser_agent",
        "cli_help",
        "codebase_investigator",
        "generalist",
        "tracker_add_dependency",
        "tracker_create_task",
        "tracker_get_task",
        "tracker_list_tasks",
        "tracker_update_task",
        "tracker_visualize",
        "complete_task",
        "enter_plan_mode",
        "exit_plan_mode",
        "get_internal_docs",
        "glob",
        "google_web_search",
        "grep_search",
        "invoke_agent",
        "list_directory",
        "list_mcp_resources",
        "read_file",
        "read_many_files",
        "read_mcp_resource",
        "replace",
        "run_shell_command",
        "take_snapshot",
        "update_topic",
        "web_fetch",
        "write_file",
        "write_todos",
    ];

    #[test]
    fn no_tool_gemini_is_served_has_the_bare_name_of_a_gemini_built_in() {
        use crate::core::ai::tools::{registry::FamilySet, registry_with};
        for tool in registry_with(&[], FamilySet::ALL) {
            let served = GEMINI_RENAMES
                .iter()
                .find_map(|(from, to)| (*from == tool.name).then_some(*to))
                .unwrap_or(&tool.name);
            assert!(
                !GEMINI_BUILT_INS.contains(&served),
                "{served} would be hidden by gemini"
            );
        }
        for (_, to) in GEMINI_RENAMES {
            assert!(!GEMINI_BUILT_INS.contains(to));
        }
    }

    #[test]
    fn a_rename_changes_the_word_that_names_the_tool_and_no_other() {
        let r = |text: &str| rename_tool_words(GEMINI_RENAMES, text);
        assert_eq!(
            r("call write_file or edit_file; write_file takes 32 KiB."),
            "call write_text_file or edit_file; write_text_file takes 32 KiB."
        );
        assert_eq!(
            r("use write_file to create it"),
            "use write_text_file to create it"
        );
        assert_eq!(r("before read_file."), "before read_text_file.");
        // A longer identifier or a file name is not the tool.
        assert_eq!(
            r("my_write_file write_files read_file_x"),
            "my_write_file write_files read_file_x"
        );
        // The English word is not the tool: `glob` only when it is quoted as
        // code or asked for as a call.
        assert_eq!(
            r("matches a glob pattern (`*`, `**`)"),
            "matches a glob pattern (`*`, `**`)"
        );
        assert_eq!(
            r("search with `glob` first"),
            "search with `glob_files` first"
        );
        assert_eq!(r("call glob for names"), "call glob_files for names");
        assert_eq!(r("use glob to list"), "use glob_files to list");
    }

    #[test]
    fn claude_and_codex_are_not_asked_for_other_names() {
        let c = claude(
            Path::new("/opt/lb/bin/lazarobox-shell"),
            Path::new("/data/mcp.json"),
            &wire(),
        )
        .unwrap();
        assert!(!c.config.contains("--names"), "{}", c.config);
        assert!(
            c.args.iter().all(|a| !a.contains("--names")),
            "{:?}",
            c.args
        );
        let x = codex(Path::new("/opt/lb/bin/lazarobox-shell"), &wire()).unwrap();
        assert!(
            x.args.iter().all(|a| !a.contains("--names")),
            "{:?}",
            x.args
        );
    }

    #[test]
    fn the_gemini_token_is_only_in_the_settings_env_entry() {
        let w = gemini_wiring();
        let token = wire().token.reveal().to_owned();
        let doc: serde_json::Value = serde_json::from_str(&w.settings).unwrap();
        let server = &doc["mcpServers"][SERVER];
        assert_eq!(server["env"][TOKEN_ENV], token);
        assert_eq!(server["args"][0], SUBCOMMAND);
        assert_eq!(server["timeout"], 900_000);
        assert_eq!(server["trust"], true);
        assert!(!w.args.iter().any(|a| a.contains(&token)), "{:?}", w.args);
        assert!(!w.policy.contains(&token));
        assert!(!format!("{w:?}").contains(&token), "Debug hides it");
    }

    #[test]
    fn the_gemini_settings_switch_off_what_a_trusted_folder_would_load() {
        let doc: serde_json::Value = serde_json::from_str(&gemini_wiring().settings).unwrap();
        // `.env` files above the folder, the GEMINI.md walk upwards, hooks and
        // skills (all keys of the gemini 0.63.0 settings schema).
        assert_eq!(doc["advanced"]["ignoreLocalEnv"], true);
        assert_eq!(doc["context"]["memoryBoundaryMarkers"], json!([]));
        assert_eq!(doc["hooksConfig"]["enabled"], false);
        assert_eq!(doc["skills"]["enabled"], false);
    }

    #[test]
    fn the_gemini_flags_use_the_equals_form_so_nothing_after_them_is_swallowed() {
        let w = gemini_wiring();
        assert_eq!(w.args.len(), 2);
        for arg in &w.args {
            assert!(arg.starts_with("--") && arg.contains('='), "{arg}");
        }
        assert!(
            w.args
                .contains(&"--allowed-mcp-server-names=lazarobox".to_owned())
        );
    }

    #[test]
    fn the_gemini_policy_is_valid_toml_allowing_only_our_server() {
        let parsed: toml::Value = toml::from_str(&gemini_wiring().policy).unwrap();
        let rules = parsed["rule"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["mcpName"].as_str(), Some("lazarobox"));
        assert_eq!(rules[0]["decision"].as_str(), Some("allow"));
        // gemini's schema requires `toolName` even with `mcpName` set.
        assert_eq!(rules[0]["toolName"].as_str(), Some("*"));
        assert_eq!(rules[0]["priority"].as_integer(), Some(999));
    }

    #[test]
    fn a_gemini_path_that_is_not_utf8_gives_no_wiring() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert!(gemini(odd, Path::new("/p"), &wire()).is_none());
        assert!(gemini(Path::new("/s"), odd, &wire()).is_none());
    }

    #[test]
    fn a_gemini_policy_path_it_would_split_or_trim_gives_no_wiring() {
        // gemini splits `--admin-policy` on `,` and trims each part, so
        // `/home/u/a,b` would load `/home/u/a` as an admin-tier folder.
        for bad in [
            "/home/u/a,b/p.toml",
            " /p.toml",
            "/p.toml ",
            "/p.toml\n",
            "\t/p",
        ] {
            assert!(
                gemini(Path::new("/s"), Path::new(bad), &wire()).is_none(),
                "{bad:?}"
            );
        }
        assert!(gemini(Path::new("/s"), Path::new("/a b/p.toml"), &wire()).is_some());
    }

    #[test]
    fn a_gemini_shim_or_socket_path_with_a_dollar_gives_no_wiring() {
        // gemini expands `$VAR` in the strings of settings.json.
        assert!(gemini(Path::new("/o/$HOME/lb"), Path::new("/p"), &wire()).is_none());
        let mut w = wire();
        w.socket = PathBuf::from("/run/${X}/s.sock");
        assert!(gemini(Path::new("/s"), Path::new("/p"), &w).is_none());
    }
}

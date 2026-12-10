//! AI engine catalog and the pure rules that turn raw probe facts into a
//! `Detection`. No IO lives here: the runtime gathers `Probe`s, `reduce`
//! classifies them.

use std::path::{Path, PathBuf};

pub mod agents;
pub mod catalog;
pub mod chat;
pub mod cloud;
pub mod codex_install;
pub mod config;
pub mod cpu_run;
pub mod eval;
pub mod gguf;
pub mod guard;
pub mod hf;
pub mod http;
pub mod install;
pub mod jail;
pub mod loadout;
pub mod marks;
pub mod mcp_catalog;
pub mod mcp_secrets;
pub mod memory;
pub mod menu;
pub mod ollama_lib;
pub mod orchestra;
pub mod parse;
pub mod picker;
pub mod sanitize;
pub mod speed;
pub mod toolchain;
pub mod tools;
pub mod window;

/// How an engine is detected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A local model server probed over HTTP on `127.0.0.1`.
    Server {
        port: u16,
        path: &'static str,
        /// Value `owned_by` must carry in at least one entry, if any.
        owner: Option<&'static str>,
    },
    /// An agent CLI found on PATH.
    Cli,
}

impl Kind {
    /// Where the engine's adapter sends what a tool returns: a loopback
    /// server keeps it on the machine, a CLI hands it to its provider. Comes
    /// from the kind alone, so no model name can change it.
    ///
    /// Known limit: this is the engine kind, not the route. The Ollama URL is
    /// hard-coded to loopback today, but an Ollama `*-cloud` model goes
    /// through the local daemon to ollama.com and still counts as `Local`.
    /// Accepted. If a host or URL setting is ever added, `Local` must mean
    /// "loopback AND not forwarding".
    pub fn locality(self) -> tools::Locality {
        match self {
            Kind::Server { .. } => tools::Locality::Local,
            Kind::Cli => tools::Locality::Cloud,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Engine {
    pub id: &'static str,
    pub kind: Kind,
    pub binary: &'static str,
}

const fn server(
    id: &'static str,
    port: u16,
    path: &'static str,
    owner: Option<&'static str>,
    binary: &'static str,
) -> Engine {
    Engine {
        id,
        kind: Kind::Server { port, path, owner },
        binary,
    }
}

const fn cli(id: &'static str) -> Engine {
    Engine {
        id,
        kind: Kind::Cli,
        binary: id,
    }
}

/// The fixed, ordered set of detectable engines.
pub const CATALOG: &[Engine] = &[
    server("ollama", 11434, "/api/tags", None, "ollama"),
    server("lmstudio", 1234, "/v1/models", None, "lms"),
    server(
        "llamacpp",
        8080,
        "/v1/models",
        Some("llamacpp"),
        "llama-server",
    ),
    server("vllm", 8000, "/v1/models", Some("vllm"), "vllm"),
    cli("claude"),
    cli("codex"),
    cli("gemini"),
    cli("opencode"),
];

/// How to start the server engine `id` by hand so that it listens on
/// `127.0.0.1:port`; `None` for an engine that is not a server. Shown, never
/// run: this text starts and installs nothing. The one program lazarobox
/// installs, and only when asked, is `llama-server` (the guided wizard in
/// `picker/install.rs`). `<model…>` is for the user to fill.
/// `binary` is where the engine's binary was found: an owned `llama-server`
/// (the guided install) is not on the user's PATH, so it is named by its
/// absolute path; a system one is named bare.
/// `data_home` is where an owned install lives; a binary outside it, or any
/// path that is not plain UTF-8, is named bare.
pub fn start_command(
    id: &str,
    port: u16,
    binary: Option<&Path>,
    data_home: Option<&Path>,
) -> Option<String> {
    let command = match id {
        "ollama" if port == 11434 => "ollama serve".to_owned(),
        "ollama" => format!("OLLAMA_HOST=127.0.0.1:{port} ollama serve"),
        "lmstudio" => format!("lms server start --port {port}"),
        "llamacpp" => {
            let owned = binary
                .filter(|b| data_home.is_some_and(|d| install::is_owned(b, d)))
                .and_then(Path::to_str)
                .filter(|text| !text.chars().any(char::is_control));
            let program = owned.map_or_else(|| "llama-server".to_owned(), shell_quote);
            format!("{program} --port {port} -m <model.gguf>")
        }
        "vllm" => format!("vllm serve <model> --host 127.0.0.1 --port {port}"),
        _ => return None,
    };
    Some(command)
}

/// `text` as one shell word: bare when it is only plain path characters,
/// else single-quoted.
fn shell_quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+@:,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// How long Ollama keeps a model loaded after a turn (`keep_alive`), as a
/// duration text such as `"30m"`: a number of seconds `n` is kept as `"<n>s"`,
/// which Ollama reads the same. A negative value keeps the model loaded, 0
/// unloads it at once. A boxed text keeps every chat request small.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeepAlive(Box<str>);

impl KeepAlive {
    /// The duration text Ollama gets.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The value of the request body.
    pub fn json(&self) -> serde_json::Value {
        self.as_str().into()
    }
}

impl From<&str> for KeepAlive {
    fn from(text: &str) -> Self {
        Self(text.into())
    }
}

/// What Ollama gets as `keep_alive` when `[ai.servers.ollama] keep_alive` is
/// unset: its own default of five minutes unloads the model between two turns
/// of a chat that is read slowly.
pub const DEFAULT_KEEP_ALIVE: &str = "30m";

/// The prompt-cache options of the local servers (#515), from
/// `[ai.servers.ollama] keep_alive` and `[ai.servers.llamacpp]
/// cache_prompt`. Unset, `cache_prompt` sends nothing and llama-server keeps
/// its default; an unset `keep_alive` sends [`DEFAULT_KEEP_ALIVE`] to Ollama.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct CacheOptions {
    pub keep_alive: Option<KeepAlive>,
    pub cache_prompt: Option<bool>,
}

/// The loopback ports of the server engines: each catalog port, unless
/// `[ai.servers.<id>] port` replaced it. Detection and chat read the same
/// value, so an engine is used where it was detected. The host is always
/// `127.0.0.1`.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct ServerPorts(Vec<(&'static str, u16)>);

impl ServerPorts {
    /// `port` for the server engine `id`; an id that is not a catalog server
    /// is ignored.
    pub fn with(mut self, id: &str, port: u16) -> Self {
        let server = CATALOG
            .iter()
            .find(|e| e.id == id && matches!(e.kind, Kind::Server { .. }));
        if let Some(engine) = server {
            self.0.retain(|(other, _)| *other != engine.id);
            self.0.push((engine.id, port));
        }
        self
    }

    /// The same `port` for every server engine.
    pub fn every(port: u16) -> Self {
        CATALOG
            .iter()
            .filter(|e| matches!(e.kind, Kind::Server { .. }))
            .fold(Self::default(), |ports, e| ports.with(e.id, port))
    }

    /// Whether `id` has its own port here, not the catalog's.
    pub fn is_set(&self, id: &str) -> bool {
        self.0.iter().any(|(other, _)| *other == id)
    }

    /// The port of the server engine `id`; `None` for any other id.
    pub fn port(&self, id: &str) -> Option<u16> {
        let catalog = CATALOG.iter().find_map(|e| match e.kind {
            Kind::Server { port, .. } if e.id == id => Some(port),
            _ => None,
        })?;
        Some(
            self.0
                .iter()
                .find_map(|(other, port)| (*other == id).then_some(*port))
                .unwrap_or(catalog),
        )
    }

    /// The catalog with these ports in place of the catalog ones.
    pub fn catalog(&self) -> Vec<Engine> {
        CATALOG
            .iter()
            .map(|e| match e.kind {
                Kind::Server { path, owner, .. } => Engine {
                    kind: Kind::Server {
                        port: self.port(e.id).expect("a catalog server has a port"),
                        path,
                        owner,
                    },
                    ..*e
                },
                Kind::Cli => *e,
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Available,
    NotRunning,
    NotInstalled,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EngineState {
    pub id: &'static str,
    pub status: Status,
    pub models: Vec<String>,
    /// `(label, value)` pairs of a CLI model list read from the account
    /// (codex today), best first and without `default`. Empty when the CLI
    /// has no listing or the listing failed.
    pub model_labels: Vec<(String, String)>,
    pub version: Option<String>,
    /// Why something about this engine is degraded, for the menu.
    pub diagnostics: Diagnostics,
    /// The server engine's binary found on PATH (`None`: not found, or not a
    /// server). Tells an owned `llama-server` from a system one.
    pub binary: Option<PathBuf>,
}

/// Short, already sanitized reasons the menu shows next to a CLI engine.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Diagnostics {
    /// Why the model list could not be read (`None`: it was, or there is none).
    pub models: Option<String>,
    /// Why this CLI would run without its jail here (`None`: it is jailed,
    /// or it has no jail).
    pub jail: Option<String>,
    /// The long form of `jail` (what to do about it), for `y` and the chat.
    pub jail_full: Option<String>,
    /// How codex is installed. For messages only: no rule reads it.
    pub install: Option<codex_install::CodexInstall>,
}

/// One finished run. An empty `Detection` means the run failed.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Detection {
    pub engines: Vec<EngineState>,
    /// The llama.cpp model files found on this machine, sorted by file name;
    /// looked for only when `llama-server` is installed.
    pub local_models: Vec<std::path::PathBuf>,
    /// `local_models` canonicalized, same order (read once at detection so
    /// availability does no disk access); empty when not computed.
    pub local_real: Vec<std::path::PathBuf>,
    /// The data home an owned install lives under; `None` when it is not
    /// known (nothing is owned then).
    pub data_home: Option<std::path::PathBuf>,
    /// Whether a Vulkan driver is registered on this machine: the install
    /// plan offers the Vulkan build only then.
    pub vulkan_icd: bool,
    /// The context window in tokens of the engines that report one (a
    /// running llama-server), by engine id.
    pub windows: Vec<(&'static str, usize)>,
    /// Size, digest and tool support of the models an engine lists (Ollama
    /// today), in listing order.
    pub model_facts: Vec<ModelFacts>,
    /// The size in bytes Ollama lists for each model, by listed name. Models
    /// share layers, so it is only an upper bound of what a delete frees.
    pub ollama_sizes: Vec<(String, u64)>,
    /// The memory the speed marks judge by.
    pub machine: speed::Machine,
}

/// What detection knows about one listed model.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ModelFacts {
    pub engine: &'static str,
    pub name: String,
    /// Parameters, from the listing's `parameter_size`; `None` when missing
    /// or unparsable.
    pub params: Option<u64>,
    /// The listing's digest: the key of the tool-support cache.
    pub digest: Option<String>,
    pub tools: marks::Tools,
    /// The model's own maximum context window in tokens, from the same
    /// `POST /api/show` reply as `tools`; `None` when the probe did not say.
    pub window: Option<usize>,
    /// The daemon says the model runs on a remote host (`remote_host` in
    /// its listing): Ollama's cloud, whatever the model is called.
    pub cloud: bool,
}

impl Detection {
    /// The size Ollama lists for model `name`, with the same `:latest` rule
    /// as [`catalog::same_model`]; `None` when it listed none.
    pub fn ollama_size(&self, name: &str) -> Option<u64> {
        self.ollama_sizes
            .iter()
            .find(|(listed, _)| catalog::same_model("ollama", listed, name))
            .map(|(_, size)| *size)
    }

    /// The facts of model `name` of engine `engine`.
    pub fn facts(&self, engine: &str, name: &str) -> Option<&ModelFacts> {
        self.model_facts
            .iter()
            .find(|f| f.engine == engine && f.name == name)
    }

    /// Whether the daemon lists model `name` of engine `engine` as running on
    /// a remote host. Matches with the `:latest` rule of
    /// [`catalog::same_model`], ASCII case-insensitive.
    pub fn cloud(&self, engine: &str, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        self.model_facts.iter().any(|f| {
            f.engine == engine
                && f.cloud
                && catalog::same_model(engine, &f.name.to_ascii_lowercase(), &name)
        })
    }

    /// The maximum context window of model `name` of engine `engine`, with
    /// the same `:latest` rule as [`catalog::same_model`].
    pub fn model_window(&self, engine: &str, name: &str) -> Option<usize> {
        self.model_facts
            .iter()
            .find(|f| f.engine == engine && catalog::same_model(engine, &f.name, name))
            .and_then(|f| f.window)
    }

    /// The known windows of the Ollama models, by listed name.
    pub fn ollama_windows(&self) -> Vec<(String, usize)> {
        self.model_facts
            .iter()
            .filter(|f| f.engine == "ollama")
            .filter_map(|f| Some((f.name.clone(), f.window?)))
            .collect()
    }

    /// Gives a listed Ollama model the window it had in `before` when this
    /// run could not read one (a probe that failed or timed out), so a flaky
    /// run never turns a known window into an unknown one and `num_ctx` stays
    /// the same. A new answer wins, and a model no longer listed is not kept.
    pub fn carry_windows(&mut self, before: &[(String, usize)]) {
        for facts in self.model_facts.iter_mut().filter(|f| f.engine == "ollama") {
            if facts.window.is_none() {
                facts.window = before
                    .iter()
                    .find(|(name, _)| catalog::same_model("ollama", name, &facts.name))
                    .map(|(_, window)| *window);
            }
        }
    }

    /// The context window of engine `id` in tokens, when it reported one.
    pub fn window(&self, id: &str) -> Option<usize> {
        self.windows
            .iter()
            .find_map(|(other, window)| (*other == id).then_some(*window))
    }
}

/// Raw facts gathered by the runtime for one engine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Probe {
    Server {
        id: &'static str,
        /// Where `llama-server`-style binary was found on PATH, if anywhere.
        binary: Option<PathBuf>,
        reply: Option<(u16, Vec<u8>)>,
    },
    Cli {
        id: &'static str,
        path: Option<PathBuf>,
        stdout: Option<Vec<u8>>,
        /// The CLI's model listing (`codex debug models`, `claude -p /model`):
        /// its raw output, or why it failed. `None` when the CLI has no
        /// listing.
        listing: Option<Result<Vec<u8>, String>>,
        /// A few words on why the CLI cannot be jailed here; `None` when it
        /// can, or when the CLI has no jail.
        jail: Option<String>,
        /// The long form of `jail`, naming the layout and what to do.
        jail_full: Option<String>,
        /// How codex is installed (messages only).
        install: Option<codex_install::CodexInstall>,
    },
}

/// Classifies raw probes into one state per catalog engine, in catalog
/// order. An engine without a probe is `NotInstalled`.
pub fn reduce(probes: &[Probe]) -> Detection {
    let engines = CATALOG
        .iter()
        .map(|engine| {
            let probe = probes.iter().find(|p| match p {
                Probe::Server { id, .. } | Probe::Cli { id, .. } => *id == engine.id,
            });
            match (probe, engine.kind) {
                (Some(Probe::Server { binary, reply, .. }), Kind::Server { owner, .. }) => {
                    server_state(engine.id, owner, binary.as_deref(), reply.as_ref())
                }
                (
                    Some(Probe::Cli {
                        path: Some(_),
                        stdout,
                        listing,
                        jail,
                        jail_full,
                        install,
                        ..
                    }),
                    Kind::Cli,
                ) => cli_state(
                    engine.id,
                    stdout.as_deref(),
                    listing.as_ref(),
                    Diagnostics {
                        models: None,
                        jail: jail.clone(),
                        jail_full: jail_full.clone(),
                        install: *install,
                    },
                ),
                _ => bare(engine.id, Status::NotInstalled),
            }
        })
        .collect();
    let tags = probes.iter().find_map(|probe| match probe {
        Probe::Server {
            id: "ollama",
            reply: Some((200, body)),
            ..
        } if body.len() <= http::MAX_BODY => Some(body),
        _ => None,
    });
    let model_facts = tags
        .and_then(|body| parse::ollama_tag_facts(body))
        .unwrap_or_default();
    let ollama_sizes = tags
        .and_then(|body| parse::ollama_tag_sizes(body))
        .unwrap_or_default();
    Detection {
        engines,
        model_facts,
        ollama_sizes,
        ..Default::default()
    }
}

/// What the menu says when the listing's output is not a model catalog.
pub const BAD_LISTING: &str = "unexpected output format";

/// What the menu says when the catalog lists no model.
pub const EMPTY_LISTING: &str = "the list is empty";

/// Reads a CLI's listing as `(label, value)` models; `None` for a foreign
/// shape.
type ListingParser = fn(&str) -> Option<Vec<(String, String)>>;

/// An available CLI. codex (`codex debug models`) and claude
/// (`claude -p /model`) have a listing; its models come after `default`. A
/// failed or empty listing gives no models and the reason: codex then offers
/// just `default`, claude its static list (see the picker).
fn cli_state(
    id: &'static str,
    stdout: Option<&[u8]>,
    listing: Option<&Result<Vec<u8>, String>>,
    notes: Diagnostics,
) -> EngineState {
    let parse: Option<ListingParser> = match id {
        "codex" => Some(parse::codex_catalog),
        "claude" => Some(parse::claude_models),
        _ => None,
    };
    let (labels, note) = match (parse, listing) {
        (Some(parse), Some(Ok(raw))) => match std::str::from_utf8(raw).ok().and_then(parse) {
            Some(labels) if labels.is_empty() => (labels, Some(EMPTY_LISTING.to_owned())),
            Some(labels) => (labels, None),
            None => (Vec::new(), Some(BAD_LISTING.to_owned())),
        },
        (Some(_), Some(Err(why))) => (Vec::new(), Some(why.clone())),
        _ => (Vec::new(), None),
    };
    let models = std::iter::once("default".to_string())
        .chain(labels.iter().map(|(_, value)| value.clone()))
        .collect();
    EngineState {
        models,
        model_labels: labels,
        version: stdout.and_then(parse::parse_version),
        diagnostics: Diagnostics {
            models: note,
            ..notes
        },
        ..bare(id, Status::Available)
    }
}

fn bare(id: &'static str, status: Status) -> EngineState {
    EngineState {
        id,
        status,
        models: Vec::new(),
        version: None,
        model_labels: Vec::new(),
        diagnostics: Diagnostics::default(),
        binary: None,
    }
}

fn server_state(
    id: &'static str,
    owner: Option<&str>,
    binary: Option<&Path>,
    reply: Option<&(u16, Vec<u8>)>,
) -> EngineState {
    let models = reply
        .filter(|(code, body)| *code == 200 && body.len() <= http::MAX_BODY)
        .and_then(|(_, body)| match id {
            "ollama" => parse::ollama_tags(body),
            _ => parse::openai_models(body, owner),
        });
    match models {
        Some(models) => EngineState {
            models,
            binary: binary.map(Path::to_path_buf),
            ..bare(id, Status::Available)
        },
        None if binary.is_some() => EngineState {
            binary: binary.map(Path::to_path_buf),
            ..bare(id, Status::NotRunning)
        },
        None => bare(id, Status::NotInstalled),
    }
}

/// The row text of a detected engine that has no chat adapter yet.
const DETECTED_ONLY: &str = "detected · not in chat yet";

/// Start of the row text of a CLI the jail will refuse to start.
pub const REFUSED: &str = "refused · ";

/// Whether `id` is a CLI that needs its jail and the jail will not hold it
/// here (its layout, or the system): chat refuses to start it. Such an
/// engine is never shown as available or offered as a working choice.
pub fn is_refused(detection: Option<&Detection>, id: &str) -> bool {
    chat::engine::JAIL_REQUIRED.contains(&id)
        && detection.is_some_and(|d| {
            d.engines.iter().any(|s| {
                s.id == id && s.status == Status::Available && s.diagnostics.jail.is_some()
            })
        })
}

/// Display text of an engine: `detecting…` before the first result,
/// `not detected` for an id outside the catalog, `unknown` when the run
/// produced nothing for it.
pub fn status_text(detection: Option<&Detection>, id: &str) -> String {
    let Some(detection) = detection else {
        return "detecting…".to_string();
    };
    let Some(engine) = CATALOG.iter().find(|e| e.id == id) else {
        return "not detected".to_string();
    };
    let Some(state) = detection.engines.iter().find(|s| s.id == id) else {
        return "unknown".to_string();
    };
    match (state.status, engine.kind) {
        (Status::NotRunning, _) => "not running".to_string(),
        (Status::NotInstalled, _) => "not installed".to_string(),
        // Detected, but chat refuses it: say so instead of reading as usable.
        // Asked of the adapter table, so the note goes away with the adapter.
        (Status::Available, _) if chat::adapters::adapter_for(id).is_none() => {
            DETECTED_ONLY.to_string()
        }
        (Status::Available, Kind::Server { .. }) => match state.models.len() {
            1 => "available · 1 model".to_string(),
            n => format!("available · {n} models"),
        },
        (Status::Available, Kind::Cli) => {
            let version = state.version.as_deref().unwrap_or("version unknown");
            // The reason replaces the version: a narrow row clips the tail,
            // and the reason matters more than the version.
            if id == "claude" && chat::adapters::claude_too_old(state.version.as_deref()) {
                return format!(
                    "available · update needed: {}+",
                    chat::adapters::claude_min_version_text()
                );
            }
            match &state.diagnostics.jail {
                // A CLI that does not run without its jail is refused, not
                // available: the chat would fail to start it.
                Some(why) if is_refused(Some(detection), id) => format!("{REFUSED}{why}"),
                Some(why) => format!("available · no jail: {why}"),
                // The layout is a note for the person; `Other` has no word.
                None => match state
                    .diagnostics
                    .install
                    .and_then(codex_install::CodexInstall::label)
                {
                    Some(how) => format!("available · {version} · {how}"),
                    None => format!("available · {version}"),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn server_ports_replace_only_the_overridden_catalog_ports() {
        let ports = ServerPorts::default().with("llamacpp", 39080);
        let catalog = ports.catalog();
        assert_eq!(catalog.len(), CATALOG.len());
        for (got, base) in catalog.iter().zip(CATALOG) {
            match (got.id, got.kind, base.kind) {
                (
                    "llamacpp",
                    Kind::Server { port, path, owner },
                    Kind::Server {
                        path: p, owner: o, ..
                    },
                ) => {
                    assert_eq!((port, path, owner), (39080, p, o));
                }
                _ => assert_eq!(got, base),
            }
        }
        assert_eq!(ServerPorts::default().catalog(), CATALOG);
    }

    #[test]
    fn each_server_has_a_loopback_start_command_on_its_port() {
        assert_eq!(
            start_command("ollama", 11434, None, None).as_deref(),
            Some("ollama serve")
        );
        assert_eq!(
            start_command("ollama", 11500, None, None).as_deref(),
            Some("OLLAMA_HOST=127.0.0.1:11500 ollama serve")
        );
        assert_eq!(
            start_command("lmstudio", 1234, None, None).as_deref(),
            Some("lms server start --port 1234")
        );
        assert_eq!(
            start_command("llamacpp", 39080, None, None).as_deref(),
            Some("llama-server --port 39080 -m <model.gguf>")
        );
        assert_eq!(
            start_command("vllm", 8000, None, None).as_deref(),
            Some("vllm serve <model> --host 127.0.0.1 --port 8000")
        );
        assert_eq!(start_command("claude", 1, None, None), None);
    }

    #[test]
    fn a_port_override_for_an_engine_that_is_not_a_server_is_ignored() {
        let ports = ServerPorts::default().with("claude", 9).with("nope", 9);
        assert_eq!(ports, ServerPorts::default());
        assert_eq!(ports.port("claude"), None);
    }

    use super::*;
    use crate::core::ai::tools::Locality;

    // Spec (agent-tools, locality): from the adapter kind, whatever the model.
    #[test]
    fn a_loopback_server_is_local_and_every_cli_is_cloud() {
        for engine in CATALOG {
            let want = match engine.kind {
                Kind::Server { .. } => Locality::Local,
                Kind::Cli => Locality::Cloud,
            };
            assert_eq!(engine.kind.locality(), want, "{}", engine.id);
        }
        let ids = |l: Locality| -> Vec<&str> {
            CATALOG
                .iter()
                .filter(|e| e.kind.locality() == l)
                .map(|e| e.id)
                .collect()
        };
        assert_eq!(
            ids(Locality::Local),
            ["ollama", "lmstudio", "llamacpp", "vllm"]
        );
        assert_eq!(
            ids(Locality::Cloud),
            ["claude", "codex", "gemini", "opencode"]
        );
    }

    #[test]
    fn catalog_has_the_eight_engines_in_order() {
        let ids: Vec<_> = CATALOG.iter().map(|e| e.id).collect();
        assert_eq!(
            ids,
            [
                "ollama", "lmstudio", "llamacpp", "vllm", "claude", "codex", "gemini", "opencode"
            ]
        );
        let bins: Vec<_> = CATALOG.iter().map(|e| e.binary).collect();
        assert_eq!(
            bins,
            [
                "ollama",
                "lms",
                "llama-server",
                "vllm",
                "claude",
                "codex",
                "gemini",
                "opencode"
            ]
        );
    }

    #[test]
    fn catalog_servers_are_local_and_clis_have_no_endpoint() {
        let kinds: Vec<_> = CATALOG.iter().map(|e| e.kind).collect();
        let server = |port, path, owner| Kind::Server { port, path, owner };
        assert_eq!(
            kinds,
            [
                server(11434, "/api/tags", None),
                server(1234, "/v1/models", None),
                server(8080, "/v1/models", Some("llamacpp")),
                server(8000, "/v1/models", Some("vllm")),
                Kind::Cli,
                Kind::Cli,
                Kind::Cli,
                Kind::Cli,
            ]
        );
    }

    const OLLAMA_OK: &str = r#"{"models":[{"name":"llama3:8b"},{"name":"qwen2.5:7b"}]}"#;
    fn facts_with(name: &str, window: Option<usize>) -> ModelFacts {
        ModelFacts {
            engine: "ollama",
            name: name.into(),
            params: None,
            digest: None,
            tools: marks::Tools::Unknown,
            window,
            cloud: false,
        }
    }

    #[test]
    fn carrying_windows_fills_only_the_listed_models_that_lost_theirs() {
        let mut next = Detection {
            model_facts: vec![
                facts_with("a:1b", None),
                facts_with("b:1b", Some(4_096)),
                facts_with("c:1b", None),
                facts_with("d", None),
            ],
            ..Default::default()
        };
        let before = [
            ("a:1b".to_owned(), 8_192),
            ("b:1b".to_owned(), 2_048),
            ("gone:1b".to_owned(), 1_024),
            ("d:latest".to_owned(), 512),
        ];
        next.carry_windows(&before);
        let got: Vec<Option<usize>> = next.model_facts.iter().map(|f| f.window).collect();
        // a keeps its old one, b keeps its new answer, c had none, d matches
        // `:latest`, and the unlisted model is not added back.
        assert_eq!(got, [Some(8_192), Some(4_096), None, Some(512)]);
    }

    #[test]
    fn reduce_leaves_facts_empty_without_a_probe() {
        assert!(reduce(&[]).model_facts.is_empty());
    }

    #[test]
    fn reduce_fills_the_facts_of_the_ollama_models() {
        let body = include_str!("../../../tests/fixtures/ollama/api-tags.json");
        let d = reduce(&[server("ollama", true, Some((200, body)))]);
        assert_eq!(d.model_facts.len(), 3);
        let f = d.facts("ollama", "deepseek-r1:70b").unwrap();
        assert_eq!(f.params, Some(70_600_000_000));
        assert_eq!(f.tools, marks::Tools::Unknown);
        assert_eq!(d.facts("ollama", "nope"), None);
        assert_eq!(d.facts("lmstudio", "deepseek-r1:70b"), None);
        // The engine state is what it was before facts existed.
        assert_eq!(
            get(&d, "ollama").unwrap().models,
            [
                "deepseek-r1:70b",
                "llama3.2:3b-ctx",
                "nomic-embed-text:latest"
            ]
        );
    }

    // The listing's size reaches the detection, tag-less names included.
    #[test]
    fn reduce_keeps_the_ollama_sizes_and_they_are_found_by_model_name() {
        let body = r#"{"models":[{"name":"qwen3:latest","size":5},{"name":"b:1"}]}"#;
        let d = reduce(&[server("ollama", true, Some((200, body)))]);
        assert_eq!(d.ollama_sizes, vec![("qwen3:latest".to_owned(), 5)]);
        assert_eq!(d.ollama_size("qwen3"), Some(5));
        assert_eq!(d.ollama_size("qwen3:latest"), Some(5));
        assert_eq!(d.ollama_size("b:1"), None);
        assert_eq!(d.model_facts.len(), 2, "the facts are unchanged");
    }

    #[test]
    fn reduce_gives_no_facts_for_a_foreign_ollama_reply_or_other_engines() {
        let d = reduce(&[server("ollama", true, Some((200, "{}")))]);
        assert!(d.model_facts.is_empty());
        let d = reduce(&[server("llamacpp", true, Some((200, LLAMA_OK)))]);
        assert!(d.model_facts.is_empty());
    }

    const LLAMA_OK: &str = r#"{"data":[{"id":"m.gguf","owned_by":"llamacpp"}]}"#;

    fn server(id: &'static str, on_path: bool, reply: Option<(u16, &str)>) -> Probe {
        Probe::Server {
            id,
            binary: on_path.then(|| PathBuf::from(format!("/usr/bin/{id}"))),
            reply: reply.map(|(code, body)| (code, body.as_bytes().to_vec())),
        }
    }

    fn state(
        id: &'static str,
        status: Status,
        models: &[&str],
        version: Option<&str>,
    ) -> Option<EngineState> {
        Some(EngineState {
            binary: None,
            id,
            status,
            models: models.iter().map(|m| m.to_string()).collect(),
            version: version.map(str::to_string),
            model_labels: Vec::new(),
            diagnostics: Default::default(),
        })
    }

    fn get(d: &Detection, id: &str) -> Option<EngineState> {
        d.engines.iter().find(|e| e.id == id).cloned()
    }

    /// Runs `reduce` over one server probe and returns its state.
    fn one(id: &'static str, on_path: bool, reply: Option<(u16, &str)>) -> Option<EngineState> {
        get(&reduce(&[server(id, on_path, reply)]), id)
    }

    fn found(id: &'static str, binary: Option<&str>, reply: Option<(u16, &str)>) -> EngineState {
        let probe = Probe::Server {
            id,
            binary: binary.map(PathBuf::from),
            reply: reply.map(|(code, body)| (code, body.as_bytes().to_vec())),
        };
        get(&reduce(&[probe]), id).expect("a catalog engine has a state")
    }

    /// `state` for a server whose binary `server(.., true, ..)` put on PATH.
    fn state_on_path(
        id: &'static str,
        status: Status,
        models: &[&str],
        version: Option<&str>,
    ) -> Option<EngineState> {
        state(id, status, models, version).map(|s| EngineState {
            binary: Some(PathBuf::from(format!("/usr/bin/{id}"))),
            ..s
        })
    }

    #[test]
    fn the_found_binary_is_reported_whether_or_not_the_server_answers() {
        let owned = "/home/u/.local/share/lazarobox/llama.cpp/current/llama-server";
        let stopped = found("llamacpp", Some(owned), None);
        assert_eq!(stopped.status, Status::NotRunning);
        assert_eq!(stopped.binary.as_deref(), Some(Path::new(owned)));
        let running = found("llamacpp", Some(owned), Some((200, LLAMA_OK)));
        assert_eq!(running.status, Status::Available);
        assert_eq!(running.binary.as_deref(), Some(Path::new(owned)));
        let absent = found("llamacpp", None, None);
        assert_eq!(absent.status, Status::NotInstalled);
        assert_eq!(absent.binary, None);
    }

    #[test]
    fn an_owned_binary_is_spawned_by_absolute_path_and_a_system_one_by_name() {
        let owned = Path::new("/home/u/.local/share/lazarobox/llama.cpp/current/llama-server");
        let data = Some(Path::new("/home/u/.local/share"));
        assert_eq!(
            start_command("llamacpp", 8080, Some(owned), data).as_deref(),
            Some(format!("{} --port 8080 -m <model.gguf>", owned.display())).as_deref()
        );
        let system = Path::new("/usr/bin/llama-server");
        assert_eq!(
            start_command("llamacpp", 8080, Some(system), data).as_deref(),
            Some("llama-server --port 8080 -m <model.gguf>")
        );
    }

    #[test]
    fn an_owned_path_with_odd_characters_is_quoted() {
        let owned = Path::new("/home/o'neil/My Data/lazarobox/llama.cpp/current/llama-server");
        let data = Some(Path::new("/home/o'neil/My Data"));
        let command = start_command("llamacpp", 8080, Some(owned), data).unwrap();
        assert!(
            command.starts_with(
                r#"'/home/o'\''neil/My Data/lazarobox/llama.cpp/current/llama-server' --port"#
            ),
            "{command}"
        );
    }

    #[test]
    fn spoofed_owned_paths_are_named_bare() {
        let data = Some(Path::new("/home/u/.local/share"));
        let bare = "llama-server --port 8080 -m <model.gguf>";
        for spoof in [
            "/opt/lazarobox/llama.cpp/bin/llama-server",
            "/home/u/lazarobox/llama.cpp/x/../../../../usr/bin/llama-server",
        ] {
            let command = start_command("llamacpp", 8080, Some(Path::new(spoof)), data);
            assert_eq!(command.as_deref(), Some(bare), "{spoof}");
        }
        // Without a known data home nothing can be owned.
        let owned = Path::new("/home/u/.local/share/lazarobox/llama.cpp/current/llama-server");
        let command = start_command("llamacpp", 8080, Some(owned), None);
        assert_eq!(command.as_deref(), Some(bare));
    }

    #[test]
    fn shell_metacharacters_in_an_owned_path_are_quoted() {
        let data = Path::new("/h/$HOME `id`");
        let owned = data.join("lazarobox/llama.cpp/current/llama-server");
        let command = start_command("llamacpp", 8080, Some(&owned), Some(data)).unwrap();
        assert!(
            command.starts_with("'/h/$HOME `id`/lazarobox/llama.cpp/current/llama-server' --port"),
            "{command}"
        );
    }

    #[test]
    fn an_owned_path_that_cannot_be_quoted_safely_is_named_bare() {
        use std::os::unix::ffi::OsStrExt;
        let bare = "llama-server --port 8080 -m <model.gguf>";
        let tail = "/lazarobox/llama.cpp/current/llama-server";
        for dir in ["/h/a\nb", "/h/a\tb", "/h/a\u{1b}[31mb", "/h/a\0b"] {
            let data = Path::new(dir);
            let owned = PathBuf::from(format!("{dir}{tail}"));
            let command = start_command("llamacpp", 8080, Some(&owned), Some(data));
            assert_eq!(command.as_deref(), Some(bare), "{dir:?}");
        }
        let mut raw = b"/h/\xff".to_vec();
        raw.extend_from_slice(tail.as_bytes());
        let owned = PathBuf::from(std::ffi::OsStr::from_bytes(&raw));
        let data = Path::new(std::ffi::OsStr::from_bytes(b"/h/\xff"));
        let command = start_command("llamacpp", 8080, Some(&owned), Some(data));
        assert_eq!(command.as_deref(), Some(bare));
    }

    #[test]
    fn server_matrix() {
        let ok = Some((200, OLLAMA_OK));
        let models = ["llama3:8b", "qwen2.5:7b"];
        assert_eq!(
            one("ollama", false, ok),
            state("ollama", Status::Available, &models, None)
        );
        assert_eq!(
            one("ollama", true, ok),
            state_on_path("ollama", Status::Available, &models, None)
        );
        assert_eq!(
            one("ollama", true, Some((200, "<html>"))),
            state_on_path("ollama", Status::NotRunning, &[], None)
        );
        assert_eq!(
            one("ollama", false, Some((200, "<html>"))),
            state("ollama", Status::NotInstalled, &[], None)
        );
    }

    #[test]
    fn closed_port_follows_the_binary_rule() {
        assert_eq!(
            one("lmstudio", true, None),
            state_on_path("lmstudio", Status::NotRunning, &[], None)
        );
        assert_eq!(
            one("lmstudio", false, None),
            state("lmstudio", Status::NotInstalled, &[], None)
        );
    }

    #[test]
    fn non_200_and_oversize_replies_are_invalid() {
        for code in [404, 503, 301] {
            assert_eq!(
                one("ollama", true, Some((code, OLLAMA_OK))),
                state_on_path("ollama", Status::NotRunning, &[], None)
            );
        }
        let big = format!(
            r#"{{"models":[{{"name":"{}"}}]}}"#,
            "x".repeat(2 * 1024 * 1024)
        );
        assert_eq!(
            one("ollama", true, Some((200, &big))),
            state_on_path("ollama", Status::NotRunning, &[], None)
        );
    }

    #[test]
    fn owned_servers_need_their_marker() {
        let foreign = r#"{"data":[{"id":"gpt-x","owned_by":"localai"}]}"#;
        let d = reduce(&[
            server("llamacpp", true, Some((200, foreign))),
            server("vllm", false, Some((200, LLAMA_OK))),
        ]);
        let stopped = get(&d, "llamacpp").map(|s| EngineState { binary: None, ..s });
        assert_eq!(stopped, state("llamacpp", Status::NotRunning, &[], None));
        assert_eq!(
            get(&d, "vllm"),
            state("vllm", Status::NotInstalled, &[], None)
        );
        assert_eq!(
            one("llamacpp", false, Some((200, LLAMA_OK))),
            state("llamacpp", Status::Available, &["m.gguf"], None)
        );
    }

    #[test]
    fn lmstudio_valid_reply_is_available_with_exact_models() {
        let body = r#"{"object":"list","data":[{"id":"gemma-3-4b"},{"id":"qwen3"}]}"#;
        for on_path in [true, false] {
            let expected = state(
                "lmstudio",
                Status::Available,
                &["gemma-3-4b", "qwen3"],
                None,
            )
            .map(|s| EngineState {
                binary: on_path.then(|| PathBuf::from("/usr/bin/lmstudio")),
                ..s
            });
            assert_eq!(one("lmstudio", on_path, Some((200, body))), expected);
        }
    }

    #[test]
    fn llamacpp_status_matrix() {
        let ok = Some((200, LLAMA_OK));
        for on_path in [true, false] {
            let expected =
                state("llamacpp", Status::Available, &["m.gguf"], None).map(|s| EngineState {
                    binary: on_path.then(|| PathBuf::from("/usr/bin/llamacpp")),
                    ..s
                });
            assert_eq!(one("llamacpp", on_path, ok), expected);
        }
        assert_eq!(
            one("llamacpp", true, Some((500, LLAMA_OK))),
            state_on_path("llamacpp", Status::NotRunning, &[], None)
        );
        assert_eq!(
            one("llamacpp", false, Some((500, LLAMA_OK))),
            state("llamacpp", Status::NotInstalled, &[], None)
        );
        assert_eq!(
            one("llamacpp", true, None),
            state_on_path("llamacpp", Status::NotRunning, &[], None)
        );
    }

    #[test]
    fn foreign_json_with_a_binary_is_not_running() {
        for body in [
            r#"{"status":"ok"}"#,
            r#"{"data":"x"}"#,
            r#"{"data":[]}"#,
            "[]",
        ] {
            assert_eq!(
                one("llamacpp", true, Some((200, body))),
                state_on_path("llamacpp", Status::NotRunning, &[], None)
            );
        }
        assert_eq!(
            one(
                "llamacpp",
                false,
                Some((200, "<html><body>It works</body></html>"))
            ),
            state("llamacpp", Status::NotInstalled, &[], None)
        );
    }

    fn cli(id: &'static str, path: Option<&str>, stdout: Option<&str>) -> Probe {
        Probe::Cli {
            id,
            path: path.map(PathBuf::from),
            stdout: stdout.map(|s| s.as_bytes().to_vec()),
            listing: None,
            jail: None,
            jail_full: None,
            install: None,
        }
    }

    #[test]
    fn cli_on_path_is_available_with_version_and_default_model() {
        let d = reduce(&[cli("codex", Some("/bin/codex"), Some("codex 0.5.0\n"))]);
        assert_eq!(
            get(&d, "codex"),
            state(
                "codex",
                Status::Available,
                &["default"],
                Some("codex 0.5.0")
            )
        );
    }

    #[test]
    fn codex_listing_becomes_labeled_models_after_default() {
        let raw = include_str!("../../../tests/fixtures/codex/debug-models.json");
        let d = reduce(&[Probe::Cli {
            id: "codex",
            path: Some(PathBuf::from("/bin/codex")),
            stdout: Some(b"codex-cli 0.162.1\n".to_vec()),
            listing: Some(Ok(raw.as_bytes().to_vec())),
            jail: None,
            jail_full: None,
            install: None,
        }]);
        let codex = get(&d, "codex").unwrap();
        assert_eq!(codex.status, Status::Available);
        assert_eq!(codex.model_labels.len(), 7);
        assert_eq!(
            codex.model_labels[0],
            ("GPT-6.1-Sol".to_string(), "gpt-6.1-sol".to_string())
        );
        assert_eq!(codex.models.len(), 8);
        assert_eq!(codex.models[0], "default");
        assert_eq!(codex.models[1], "gpt-6.1-sol");
        assert_eq!(codex.diagnostics.models, None, "a good list needs no note");
    }

    fn codex_with(listing: Option<Result<&[u8], &str>>) -> EngineState {
        let d = reduce(&[Probe::Cli {
            id: "codex",
            path: Some(PathBuf::from("/bin/codex")),
            stdout: None,
            listing: listing.map(|l| l.map(<[u8]>::to_vec).map_err(str::to_owned)),
            jail: None,
            jail_full: None,
            install: None,
        }]);
        get(&d, "codex").unwrap()
    }

    #[test]
    fn a_failed_or_foreign_listing_leaves_just_default_and_says_why() {
        let none = codex_with(None);
        assert_eq!(none.models, ["default"]);
        assert_eq!(none.diagnostics.models, None, "no listing, nothing to say");
        let cases: [(Result<&[u8], &str>, &str); 5] = [
            (
                Err("codex exited 1: not logged in"),
                "codex exited 1: not logged in",
            ),
            (Ok(b"not json"), BAD_LISTING),
            (Ok(b"{\"data\":[]}"), BAD_LISTING),
            (Ok(&[0xff, 0xfe, 0x00]), BAD_LISTING),
            (Ok(b"{\"models\":[]}"), EMPTY_LISTING),
        ];
        for (listing, note) in cases {
            let codex = codex_with(Some(listing));
            assert_eq!(codex.models, ["default"], "{note}");
            assert!(codex.model_labels.is_empty(), "{note}");
            assert_eq!(codex.diagnostics.models.as_deref(), Some(note));
            assert_eq!(codex.status, Status::Available);
        }
    }

    fn claude_with(listing: Option<Result<&[u8], &str>>) -> EngineState {
        let d = reduce(&[Probe::Cli {
            id: "claude",
            path: Some(PathBuf::from("/bin/claude")),
            stdout: Some(b"2.1.322 (Claude Code)\n".to_vec()),
            listing: listing.map(|l| l.map(<[u8]>::to_vec).map_err(str::to_owned)),
            jail: None,
            jail_full: None,
            install: None,
        }]);
        get(&d, "claude").unwrap()
    }

    #[test]
    fn claude_listing_becomes_its_aliases_after_default() {
        let raw = parse::claude_tests::REAL_REPLY.as_bytes();
        let claude = claude_with(Some(Ok(raw)));
        let aliases = [
            "sonnet",
            "opus",
            "haiku",
            "fable",
            "best",
            "sonnet[1m]",
            "opus[1m]",
            "fable[1m]",
            "opusplan",
        ];
        let labels: Vec<(String, String)> = aliases
            .iter()
            .map(|a| ((*a).to_owned(), (*a).to_owned()))
            .collect();
        assert_eq!(claude.model_labels, labels);
        let mut models = vec!["default"];
        models.extend(aliases);
        assert_eq!(claude.models, models);
        assert_eq!(claude.diagnostics.models, None, "a good list needs no note");
        assert_eq!(claude.version.as_deref(), Some("2.1.322 (Claude Code)"));
    }

    #[test]
    fn a_failed_or_foreign_claude_listing_has_no_aliases_and_says_why() {
        let none = claude_with(None);
        assert_eq!(none.models, ["default"]);
        assert_eq!(none.diagnostics.models, None, "no listing, nothing to say");
        let failed =
            parse::claude_tests::REAL_REPLY.replace("\"is_error\":false", "\"is_error\":true");
        let cases: [(Result<&[u8], &str>, &str); 5] = [
            (Err("timed out after 5 s"), "timed out after 5 s"),
            (Ok(b"not json"), BAD_LISTING),
            (Ok(failed.as_bytes()), BAD_LISTING),
            (Ok(&[0xff, 0xfe, 0x00]), BAD_LISTING),
            (
                Ok(br#"{"type":"result","is_error":false,"num_turns":0,"result":"Available: default, or a full model ID."}"#),
                EMPTY_LISTING,
            ),
        ];
        for (listing, note) in cases {
            let claude = claude_with(Some(listing));
            assert_eq!(claude.models, ["default"], "{note}");
            assert!(claude.model_labels.is_empty(), "{note}");
            assert_eq!(claude.diagnostics.models.as_deref(), Some(note));
            assert_eq!(claude.status, Status::Available);
        }
    }

    #[test]
    fn gemini_never_reads_a_listing() {
        let d = reduce(&[Probe::Cli {
            id: "gemini",
            path: Some(PathBuf::from("/bin/gemini")),
            stdout: None,
            listing: Some(Ok(
                br#"{"models":[{"slug":"x","visibility":"list"}]}"#.to_vec()
            )),
            jail: None,
            jail_full: None,
            install: None,
        }]);
        assert_eq!(
            get(&d, "gemini"),
            state("gemini", Status::Available, &["default"], None)
        );
    }

    #[test]
    fn cli_off_path_is_not_installed() {
        let d = reduce(&[cli("opencode", None, None)]);
        assert_eq!(
            get(&d, "opencode"),
            state("opencode", Status::NotInstalled, &[], None)
        );
    }

    #[test]
    fn cli_without_version_output_is_still_available() {
        for stdout in [None, Some(""), Some(" \n")] {
            let d = reduce(&[cli("claude", Some("/bin/claude"), stdout)]);
            assert_eq!(
                get(&d, "claude"),
                state("claude", Status::Available, &["default"], None)
            );
        }
    }

    #[test]
    fn reduce_returns_eight_entries_in_catalog_order() {
        let d = reduce(&[
            cli("opencode", None, None),
            server("vllm", false, None),
            cli("codex", Some("/bin/codex"), None),
        ]);
        let ids: Vec<_> = d.engines.iter().map(|e| e.id).collect();
        assert_eq!(
            ids,
            [
                "ollama", "lmstudio", "llamacpp", "vllm", "claude", "codex", "gemini", "opencode"
            ]
        );
    }

    fn text(d: &Detection, id: &str) -> String {
        status_text(Some(d), id)
    }

    #[test]
    fn status_text_formats_every_status() {
        let models = |n: usize| vec!["m".to_string(); n];
        let mk = |id, status, models, version: Option<&str>| EngineState {
            models,
            version: version.map(str::to_string),
            model_labels: Vec::new(),
            diagnostics: Default::default(),
            ..bare(id, status)
        };
        let d = Detection {
            engines: vec![
                mk("ollama", Status::Available, models(2), None),
                mk("lmstudio", Status::Available, models(1), None),
                mk("llamacpp", Status::Available, models(0), None),
                mk("vllm", Status::NotRunning, vec![], None),
                mk("claude", Status::Available, models(1), None),
                mk("codex", Status::Available, models(1), Some("0.5.0")),
                mk("gemini", Status::NotInstalled, vec![], None),
            ],
            ..Default::default()
        };
        assert_eq!(text(&d, "ollama"), "available · 2 models");
        assert_eq!(text(&d, "lmstudio"), "available · 1 model");
        assert_eq!(text(&d, "llamacpp"), "available · 0 models");
        assert_eq!(text(&d, "vllm"), "not running");
        assert_eq!(text(&d, "claude"), "available · version unknown");
        assert_eq!(text(&d, "codex"), "available · 0.5.0");
        assert_eq!(text(&d, "gemini"), "not installed");
    }

    #[test]
    fn a_claude_without_a_jail_runs_bare_and_keeps_the_reason_first() {
        let mut claude = state_of("claude", Some("2.1.300"));
        claude.diagnostics.jail = Some("Landlock ABI 2, needs 3+".to_owned());
        let d = Detection {
            engines: vec![claude],
            ..Default::default()
        };
        assert_eq!(
            text(&d, "claude"),
            "available · no jail: Landlock ABI 2, needs 3+"
        );
        assert!(!is_refused(Some(&d), "claude"));
    }

    #[test]
    fn a_cli_that_needs_its_jail_is_refused_not_available() {
        for (id, why) in [
            ("codex", "…/bin is run and written"),
            ("gemini", "~/.nvm too broad"),
            ("codex", "Landlock ABI 2, needs 3+"),
        ] {
            let mut cli = state_of(id, Some("1.0.0"));
            cli.diagnostics.jail = Some(why.to_owned());
            let d = Detection {
                engines: vec![cli],
                ..Default::default()
            };
            assert_eq!(text(&d, id), format!("refused · {why}"));
            assert!(is_refused(Some(&d), id));
        }
        assert!(!is_refused(None, "codex"));
    }

    #[test]
    fn the_install_layout_follows_the_version_and_other_says_nothing() {
        use codex_install::CodexInstall::{Homebrew, Other, Standalone};
        let with = |install| {
            let mut codex = state_of("codex", Some("codex-cli 0.153.4"));
            codex.version = Some("0.153.4".to_owned());
            codex.diagnostics.install = Some(install);
            Detection {
                engines: vec![codex],
                ..Default::default()
            }
        };
        assert_eq!(
            text(&with(Standalone), "codex"),
            "available · 0.153.4 · standalone"
        );
        assert_eq!(
            text(&with(Homebrew), "codex"),
            "available · 0.153.4 · homebrew"
        );
        assert_eq!(text(&with(Other), "codex"), "available · 0.153.4");
    }

    fn state_of(id: &'static str, version: Option<&str>) -> EngineState {
        EngineState {
            version: version.map(str::to_owned),
            ..bare(id, Status::Available)
        }
    }

    #[test]
    fn a_jail_note_of_the_probe_reaches_the_state_of_a_cli_only() {
        let probe = |id, jail: Option<&str>| Probe::Cli {
            id,
            path: Some(PathBuf::from("/bin/x")),
            stdout: None,
            listing: None,
            jail: jail.map(str::to_owned),
            jail_full: None,
            install: None,
        };
        let d = reduce(&[probe("codex", Some("needs Linux")), probe("claude", None)]);
        assert_eq!(
            get(&d, "codex").unwrap().diagnostics.jail.as_deref(),
            Some("needs Linux")
        );
        assert_eq!(get(&d, "claude").unwrap().diagnostics.jail, None);
    }

    #[test]
    fn status_text_covers_pending_failed_and_foreign_ids() {
        assert_eq!(status_text(None, "ollama"), "detecting…");
        assert_eq!(text(&Detection::default(), "ollama"), "unknown");
        assert_eq!(text(&reduce(&[]), "mystery"), "not detected");
    }

    #[test]
    fn a_detected_engine_without_a_chat_adapter_says_it_is_detected_only() {
        let d = Detection {
            engines: CATALOG
                .iter()
                .map(|e| EngineState {
                    models: vec!["m".to_owned()],
                    version: Some("1.19.0".to_owned()),
                    ..bare(e.id, Status::Available)
                })
                .collect(),
            ..Default::default()
        };
        let (mut with, mut without) = (0, 0);
        for e in CATALOG {
            let row = status_text(Some(&d), e.id);
            if chat::adapters::adapter_for(e.id).is_some() {
                with += 1;
                assert!(!row.contains("not in chat"), "{}: {row}", e.id);
            } else {
                without += 1;
                assert_eq!(row, "detected · not in chat yet", "{}", e.id);
            }
        }
        // Both branches ran: the loop is not vacuous.
        assert!(with > 0 && without > 0);
    }

    #[test]
    fn an_engine_without_an_adapter_that_is_not_detected_keeps_its_plain_status() {
        let d = Detection {
            engines: vec![
                bare("opencode", Status::NotInstalled),
                bare("vllm", Status::NotRunning),
            ],
            ..Default::default()
        };
        assert_eq!(text(&d, "opencode"), "not installed");
        assert_eq!(text(&d, "vllm"), "not running");
    }

    #[test]
    fn an_outdated_claude_row_says_an_update_is_needed() {
        let mk = |id, version: Option<&str>| EngineState {
            binary: None,
            id,
            status: Status::Available,
            models: vec!["default".to_owned()],
            version: version.map(str::to_owned),
            model_labels: Vec::new(),
            diagnostics: Diagnostics::default(),
        };
        let d = Detection {
            engines: vec![
                mk("claude", Some("2.1.200 (Claude Code)")),
                mk("codex", Some("codex-cli 0.1.0")),
            ],
            ..Default::default()
        };
        assert_eq!(
            status_text(Some(&d), "claude"),
            "available · update needed: 2.1.259+"
        );
        // Only claude is gated.
        assert_eq!(
            status_text(Some(&d), "codex"),
            "available · codex-cli 0.1.0"
        );
        for version in [Some("2.1.259 (Claude Code)"), None, Some("weird")] {
            let d = Detection {
                engines: vec![mk("claude", version)],
                ..Default::default()
            };
            let want = format!("available · {}", version.unwrap_or("version unknown"));
            assert_eq!(status_text(Some(&d), "claude"), want, "{version:?}");
        }
    }
}

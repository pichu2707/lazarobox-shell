//! The server state that turns and detection read when they run: the port of
//! each server engine, the llama-server lazarobox manages and how long it may
//! sit unused. A menu save that turns the managed server on replaces it, and
//! one that changes the idle time sets it, with no restart.

use std::{
    collections::HashSet,
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant},
};

use super::{Managed, cpu_check::CpuCheck};
use crate::core::ai::{
    CacheOptions, Detection, ServerPorts, catalog::same_model, chat::engine::ChatRequest,
    config::OllamaOptions, speed::Machine, window::ollama_num_ctx,
};

#[derive(Clone, Default)]
pub struct LiveServers(Arc<RwLock<State>>);

#[derive(Default)]
struct State {
    ports: ServerPorts,
    managed: Option<Arc<Managed>>,
    /// How long the managed server may sit unused; `None` never stops it.
    idle: Option<Duration>,
    /// The context cap every Ollama turn carries.
    ollama: OllamaOptions,
    /// The own window of each Ollama model detection has read, by name.
    windows: Vec<(String, usize)>,
    /// The prompt-cache options every turn carries.
    cache: CacheOptions,
    /// The Ollama models the daemon lists as remote, as the last detection
    /// read them (a `Detection` holding only those facts).
    remote: Option<Detection>,
    /// Local-only mode, as last saved: detection skips the model listings.
    local_only: bool,
    /// The machine the speed marks judge by, as the last detection read it.
    machine: Machine,
    /// The Ollama models already checked for a CPU run this session.
    checked: HashSet<String>,
    /// The Ollama models whose check is under way (one pane at a time).
    claimed: HashSet<String>,
}

impl LiveServers {
    pub fn new(ports: ServerPorts, managed: Option<Arc<Managed>>) -> Self {
        Self(Arc::new(RwLock::new(State {
            ports,
            managed,
            idle: None,
            ollama: OllamaOptions::default(),
            windows: Vec::new(),
            cache: CacheOptions::default(),
            remote: None,
            local_only: false,
            machine: Machine::default(),
            checked: HashSet::new(),
            claimed: HashSet::new(),
        })))
    }

    /// The port of every server engine now: llamacpp's is the managed
    /// server's, which moves to the port it runs on once it starts.
    pub fn ports(&self) -> ServerPorts {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        match &state.managed {
            Some(managed) => state.ports.clone().with("llamacpp", managed.port()),
            None => state.ports.clone(),
        }
    }

    /// The llama-server llamacpp turns start now, if any.
    pub fn managed(&self) -> Option<Arc<Managed>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .managed
            .clone()
    }

    /// Sets the prompt-cache options every turn carries.
    pub fn set_cache(&self, cache: CacheOptions) {
        self.0.write().unwrap_or_else(PoisonError::into_inner).cache = cache;
    }

    /// The prompt-cache options of the config.
    pub fn cache(&self) -> CacheOptions {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        state.cache.clone()
    }

    /// Whether local-only mode is on (a save sets it, with no restart).
    pub fn local_only(&self) -> bool {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .local_only
    }

    pub fn set_local_only(&self, on: bool) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .local_only = on;
    }

    /// Sets how long the managed server may sit unused; `None` never stops it.
    pub fn set_idle(&self, idle: Option<Duration>) {
        self.0.write().unwrap_or_else(PoisonError::into_inner).idle = idle;
    }

    /// Points the engines at other ports (tests move a fake server).
    #[cfg(test)]
    pub fn set_ports(&self, ports: ServerPorts) {
        self.0.write().unwrap_or_else(PoisonError::into_inner).ports = ports;
    }

    /// Sets the context cap of Ollama turns.
    pub fn set_ollama(&self, options: OllamaOptions) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .ollama = options;
    }

    /// The Ollama windows known now, by listed name.
    pub fn ollama_windows(&self) -> Vec<(String, usize)> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .windows
            .clone()
    }

    /// Replaces the known Ollama windows: what the last detection read, with
    /// the ones a failed probe could not read carried over.
    pub fn set_ollama_windows(&self, windows: Vec<(String, usize)>) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .windows = windows;
    }

    /// Keeps the Ollama models `detection` lists as remote, for the egress
    /// guard: a cloud model copied under a local name is still cloud.
    pub fn set_ollama_remote(&self, detection: &Detection) {
        let remote = Detection {
            model_facts: detection
                .model_facts
                .iter()
                .filter(|f| f.engine == "ollama" && f.cloud)
                .cloned()
                .collect(),
            ..Detection::default()
        };
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remote = Some(remote);
    }

    /// Whether a turn of `engine` with `model` leaves the machine, by name
    /// and by what the last detection listed as remote. A model not probed
    /// yet is judged by name alone.
    pub fn is_cloud(&self, engine: &str, model: Option<&str>) -> bool {
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        crate::core::ai::guard::is_cloud(engine, model, state.remote.as_ref())
    }

    /// The one answer to "does this turn leave the machine": the first call
    /// for a request judges it ([`Self::is_cloud`]) and stamps it on the
    /// request; every later one gives the stamp back, so a detection that
    /// lands mid-turn never gives the request and its tools different answers.
    pub fn cloud_of(&self, request: &mut ChatRequest) -> bool {
        match request.cloud {
            Some(cloud) => cloud,
            None => {
                let cloud = self.is_cloud(&request.engine, request.model.as_deref());
                request.cloud = Some(cloud);
                cloud
            }
        }
    }

    /// Puts the Ollama window on `request` when it is an Ollama turn: the
    /// same value for chat, compaction, summary and worker turns, so the
    /// model is never reloaded because of them. Other engines are untouched.
    pub fn stamp(&self, request: &mut ChatRequest) {
        if request.engine != "ollama" {
            return;
        }
        let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let max = request.model.as_deref().and_then(|model| {
            state
                .windows
                .iter()
                .find(|(name, _)| same_model("ollama", name, model))
                .map(|(_, window)| *window)
        });
        request.ollama.num_ctx = ollama_num_ctx(max, state.ollama.num_ctx_cap);
    }

    /// The machine the last detection read.
    pub fn set_machine(&self, machine: Machine) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .machine = machine;
    }

    /// The CPU-run check of an Ollama turn of `request`, once per model per
    /// session: none for another engine, a cloud model or a machine without
    /// a GPU, where nothing could be said.
    pub fn cpu_check(&self, request: &ChatRequest) -> Option<CpuCheck> {
        let model = request
            .model
            .clone()
            .filter(|_| request.engine == "ollama")?;
        if self.is_cloud("ollama", Some(&model)) {
            return None;
        }
        let port = self.ports().port("ollama")?;
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        state.machine.vram?;
        if state.checked.contains(&model) || !state.claimed.insert(model.clone()) {
            return None;
        }
        Some(CpuCheck {
            live: self.clone(),
            port,
            model,
            machine: state.machine.clone(),
        })
    }

    /// The check of `model` read and parsed `/api/ps`: never again this session.
    pub(super) fn mark_checked(&self, model: &str) {
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        state.claimed.remove(model);
        state.checked.insert(model.to_owned());
    }

    /// The check of `model` ended: another turn may check it unless it was
    /// marked checked.
    pub(super) fn release_claim(&self, model: &str) {
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        state.claimed.remove(model);
    }

    /// Stops the managed server when it was unused for the idle time up to
    /// `now` (see [`Managed::stop_if_idle`]). `true` when it stopped it.
    pub async fn stop_if_idle(&self, now: Instant) -> bool {
        let (managed, idle) = {
            let state = self.0.read().unwrap_or_else(PoisonError::into_inner);
            (state.managed.clone(), state.idle)
        };
        match (managed, idle) {
            (Some(managed), Some(idle)) => managed.stop_if_idle(idle, now).await,
            _ => false,
        }
    }

    /// Makes `managed` the server llamacpp turns start, on its port. The one
    /// it replaces is returned, for the caller to retire.
    pub fn manage(&self, managed: Arc<Managed>) -> Option<Arc<Managed>> {
        let mut state = self.0.write().unwrap_or_else(PoisonError::into_inner);
        state.managed.replace(managed)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::core::ai::chat::engine::{OllamaWire, Tools};

    fn request(engine: &str, model: &str) -> ChatRequest {
        ChatRequest {
            local_only: None,
            connectors: None,
            drive_grant: None,
            engine: engine.into(),
            model: Some(model.into()),
            system: String::new(),
            memory: None,
            messages: Vec::new(),
            tools: Tools::Off,
            families: crate::core::ai::tools::registry::FamilySet::LEGACY,
            ollama: OllamaWire::default(),
            github_read: false,
            shell_blocked: false,
            typed: Vec::new(),
            cloud: None,
            cache: CacheOptions::default(),
        }
    }

    fn live() -> LiveServers {
        let live = LiveServers::default();
        live.set_ollama(OllamaOptions {
            num_ctx_cap: 16_384,
        });
        live.set_ollama_windows(vec![
            ("big:8b".into(), 131_072),
            ("tiny:latest".into(), 4_096),
        ]);
        live
    }

    #[test]
    fn an_ollama_turn_gets_the_capped_window() {
        let live = live();
        let mut req = request("ollama", "big:8b");
        live.stamp(&mut req);
        assert_eq!(
            req.ollama,
            OllamaWire {
                num_ctx: Some(16_384)
            }
        );
        let mut small = request("ollama", "tiny");
        live.stamp(&mut small);
        assert_eq!(small.ollama.num_ctx, Some(4_096), "the :latest tag matches");
    }

    #[test]
    fn an_unknown_window_stamps_no_context() {
        let mut req = request("ollama", "mystery:1b");
        live().stamp(&mut req);
        assert_eq!(req.ollama, OllamaWire::default());
    }

    #[test]
    fn the_stamp_is_the_same_on_every_turn_and_follows_the_cap() {
        let live = live();
        // Chat, compaction and a worker turn: three requests of one model.
        let mut turns = [
            request("ollama", "big:8b"),
            request("ollama", "big:8b"),
            request("ollama", "big:8b"),
        ];
        for turn in &mut turns {
            live.stamp(turn);
        }
        let want = OllamaWire {
            num_ctx: Some(16_384),
        };
        assert!(turns.iter().all(|t| t.ollama == want), "{turns:?}");
        live.set_ollama(OllamaOptions { num_ctx_cap: 8_192 });
        live.stamp(&mut turns[0]);
        assert_eq!(turns[0].ollama.num_ctx, Some(8_192));
    }

    #[test]
    fn other_engines_are_never_stamped() {
        for engine in ["llamacpp", "lmstudio", "vllm", "claude", "codex", "gemini"] {
            let mut req = request(engine, "big:8b");
            live().stamp(&mut req);
            assert_eq!(req.ollama, OllamaWire::default(), "{engine}");
        }
    }

    fn server(model: &str, port: u16) -> Arc<Managed> {
        Arc::new(Managed::new("".into(), PathBuf::from(model), port, None))
    }

    #[test]
    fn managing_moves_llamacpp_to_the_server_s_port_and_hands_back_the_old_one() {
        let ports = ServerPorts::default()
            .with("llamacpp", 8080)
            .with("vllm", 8001);
        let first = server("/m/a.gguf", 39281);
        let live = LiveServers::new(ports, Some(Arc::clone(&first)));
        let copy = live.clone();
        let second = server("/m/b.gguf", 39090);
        let old = live.manage(Arc::clone(&second)).expect("the first one");
        assert!(Arc::ptr_eq(&old, &first));
        // Every copy sees the change.
        assert!(Arc::ptr_eq(&copy.managed().unwrap(), &second));
        assert_eq!(copy.ports().port("llamacpp"), Some(39090));
        assert_eq!(copy.ports().port("vllm"), Some(8001));
    }

    #[test]
    fn the_first_managed_server_replaces_nothing() {
        let live = LiveServers::default();
        assert!(live.managed().is_none());
        assert!(live.manage(server("/m/a.gguf", 39281)).is_none());
        assert_eq!(live.ports().port("llamacpp"), Some(39281));
    }

    fn gpu_live() -> LiveServers {
        let live = LiveServers::new(ServerPorts::every(11_434), None);
        live.set_machine(Machine {
            ram: Some(32_000_000_000),
            vram: Some(16_000_000_000),
            gpu_note: None,
        });
        live
    }

    #[test]
    fn a_check_in_flight_blocks_a_second_one_for_the_model() {
        let live = gpu_live();
        let req = request("ollama", "qwen3:14b");
        let first = live.cpu_check(&req);
        assert!(first.is_some());
        assert!(live.cpu_check(&req).is_none(), "one check at a time");
        assert!(live.cpu_check(&request("ollama", "other:1b")).is_some());
    }

    #[test]
    fn a_check_dropped_without_reading_ps_leaves_the_model_unchecked() {
        let live = gpu_live();
        let req = request("ollama", "qwen3:14b");
        // A turn that errored, was cancelled or only called a tool never ran
        // its check: the next turn may.
        drop(live.cpu_check(&req));
        assert!(live.cpu_check(&req).is_some());
    }
}

//! The CPU-run hint of an Ollama turn: once per model per session, after the
//! model's first reply bytes (it is loaded by then), one `GET /api/ps`. It is
//! an optional hint: whatever goes wrong reading it, it says nothing, and the
//! model stays unchecked until a read of `/api/ps` parsed.

use tokio::task::JoinHandle;

use super::live::LiveServers;
use crate::{
    core::ai::{
        cpu_run::{gpu_share, is_ps, notice},
        speed::Machine,
    },
    runtime::ai_detect::http_get,
};

/// What one check needs; it runs off the turn's loop. It holds the claim on
/// its model: dropped without a parsed read (the turn failed, was cancelled
/// or never answered), the claim is released and a later turn checks again.
pub struct CpuCheck {
    pub(super) live: LiveServers,
    pub(super) port: u16,
    pub(super) model: String,
    pub(super) machine: Machine,
}

impl CpuCheck {
    /// The line to show, when Ollama loaded the model mostly on the CPU
    /// though it fits the GPU. Bounded by the detection GET limit.
    pub async fn run(self) -> Option<String> {
        // 127.0.0.1 on purpose: the local `Machine` applies to it (a tunnel to
        // a remote box is a known limit).
        let (status, body) = http_get(self.port, "/api/ps").await?;
        if status != 200 || !is_ps(&body) {
            return None;
        }
        self.live.mark_checked(&self.model);
        let gpu = gpu_share(&body, &self.model, &self.machine)?;
        Some(notice(&self.model, gpu))
    }
}

impl Drop for CpuCheck {
    fn drop(&mut self) {
        self.live.release_claim(&self.model);
    }
}

/// A running check that ends with the turn: its late result is dropped.
pub struct Running(pub(super) JoinHandle<Option<String>>);

impl Running {
    pub fn start(check: CpuCheck) -> Self {
        Self(tokio::spawn(check.run()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

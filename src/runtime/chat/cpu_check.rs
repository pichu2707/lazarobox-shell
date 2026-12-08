//! The CPU-run hint of an Ollama turn: once per model per session, after the
//! model's first reply bytes (it is loaded by then), one `GET /api/ps`. It is
//! an optional hint: whatever goes wrong reading it, it says nothing.

use crate::{
    core::ai::{
        cpu_run::{gpu_share, notice},
        speed::Machine,
    },
    runtime::ai_detect::http_get,
};

/// What one check needs; it runs off the turn's loop.
pub struct CpuCheck {
    pub(super) port: u16,
    pub(super) model: String,
    pub(super) machine: Machine,
}

impl CpuCheck {
    /// The line to show, when Ollama loaded the model mostly on the CPU
    /// though it fits the GPU. Bounded by the detection GET limit.
    pub async fn run(self) -> Option<String> {
        let (status, body) = http_get(self.port, "/api/ps").await?;
        if status != 200 {
            return None;
        }
        let gpu = gpu_share(&body, &self.model, &self.machine)?;
        Some(notice(&self.model, gpu))
    }
}

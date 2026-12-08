//! Whether Ollama runs a model on the CPU that fits the GPU. Pure.
//!
//! `GET /api/ps` lists the loaded models with their `size` and the part of it
//! in GPU memory, `size_vram` (the PROCESSOR column of `ollama ps` comes from
//! the two). A model this machine marks [`Speed::Fast`] that sits mostly in
//! RAM was loaded without the GPU: an Ollama service that started before the
//! driver was ready does it, and the answers stay right, only slow.

use serde_json::Value;

use super::{
    catalog::same_model,
    speed::{Machine, Speed},
};

/// The GPU share, in percent, of `model` in a `/api/ps` body, when it is
/// under half and the model fits the GPU of `machine` by the size Ollama
/// loaded (the context included, so a model at the edge is never reported).
/// `None` for any other case, including a body that is not a `/api/ps` reply.
pub fn gpu_share(body: &[u8], model: &str, machine: &Machine) -> Option<u8> {
    let list: Value = serde_json::from_slice(body).ok()?;
    let loaded = list.get("models")?.as_array()?.iter().find(|m| {
        m.get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| same_model("ollama", name, model))
    })?;
    let size = loaded.get("size")?.as_u64().filter(|&s| s > 0)?;
    let vram = loaded.get("size_vram")?.as_u64()?;
    if vram.saturating_mul(2) >= size || machine.speed(size) != Some(Speed::Fast) {
        return None;
    }
    Some(u8::try_from(u128::from(vram) * 100 / u128::from(size)).unwrap_or(0))
}

/// Whether `body` is a `/api/ps` reply (a `models` list), whatever it lists.
pub fn is_ps(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .is_some_and(|list| list.get("models").is_some_and(Value::is_array))
}

/// The line shown once per model: fixed text, nothing of the conversation.
pub fn notice(model: &str, gpu: u8) -> String {
    notice_for(model, gpu, cfg!(target_os = "linux"))
}

/// [`notice`] for a given OS: only Linux names the `systemctl` command.
pub fn notice_for(model: &str, gpu: u8, linux: bool) -> String {
    let restart = if linux {
        "restart Ollama (systemctl restart ollama)"
    } else {
        "restart Ollama"
    };
    format!(
        "ollama runs {model} on CPU ({gpu}% GPU) though it fits the GPU; if no other program is using the GPU, {restart}"
    )
}

#[cfg(test)]
mod tests;

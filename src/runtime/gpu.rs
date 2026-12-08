//! The memory the speed marks judge by: the system RAM and the GPU's memory
//! from `nvidia-smi` (also on WSL), read once per run, off the UI thread (it
//! rides on the first detection).
//!
//! A machine without `nvidia-smi` is a machine without a GPU: not an error.
//! A failure for any other reason (a timeout, a driver error, an output with
//! no figure) leaves the same marks but comes back as a note, so the picker
//! can say why every model reads `slow`. On Apple Silicon the memory is
//! unified: no `nvidia-smi` runs and the GPU gets its share of the RAM.

use std::{ffi::OsStr, process::Stdio, time::Duration};

use tokio::{process::Command, sync::OnceCell};

use super::ai_detect::{RunFailure, find_on_path, run_capped_why};
use crate::core::ai::speed::{self, Machine};

/// Longest `nvidia-smi` may run: it is a single query, but a driver that
/// hangs must not hold the detection.
const SMI_TIMEOUT: Duration = Duration::from_secs(5);

/// Most `nvidia-smi` output kept: one line per GPU.
const SMI_CAP: usize = 4096;

/// What reading the GPU gave.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Reading {
    pub vram: Option<u64>,
    pub note: Option<String>,
}

static SMI: OnceCell<Reading> = OnceCell::const_new();

/// The machine the marks judge by. `nvidia-smi` is read the first time only.
pub async fn machine(path: &OsStr) -> Machine {
    let ram = super::hf::total_ram();
    let apple = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let reading = if apple {
        Reading::default()
    } else {
        SMI.get_or_init(|| read(path, SMI_TIMEOUT)).await.clone()
    };
    machine_of(ram, apple, reading)
}

/// The machine from its parts.
fn machine_of(ram: Option<u64>, apple_silicon: bool, reading: Reading) -> Machine {
    let vram = if apple_silicon {
        ram.map(speed::unified_vram)
    } else {
        reading.vram
    };
    Machine {
        ram,
        vram,
        gpu_note: reading.note,
    }
}

/// Runs `nvidia-smi` found on `path` and reads the GPU memory off its output.
async fn read(path: &OsStr, limit: Duration) -> Reading {
    let Some(program) = find_on_path("nvidia-smi", path) else {
        return Reading::default();
    };
    let done = run_capped_why(
        || {
            let mut command = Command::new(&program);
            command
                .args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .process_group(0);
            command
        },
        limit,
        SMI_CAP,
    )
    .await;
    reading_of(done, limit)
}

/// The reading of a finished run.
fn reading_of(done: Result<Vec<u8>, RunFailure>, limit: Duration) -> Reading {
    let note = |why: String| Reading {
        vram: None,
        note: Some(format!("GPU not read, marks assume none: {why}")),
    };
    match done {
        Ok(out) => match speed::parse_vram(&String::from_utf8_lossy(&out)) {
            Some(vram) => Reading {
                vram: Some(vram),
                note: None,
            },
            None => note("nvidia-smi gave no memory figure".to_owned()),
        },
        // Gone between the lookup and the start: no GPU, as if not installed.
        Err(RunFailure::Spawn) => Reading::default(),
        Err(why) => note(why.text("nvidia-smi", limit, SMI_CAP)),
    }
}

#[cfg(test)]
mod tests;

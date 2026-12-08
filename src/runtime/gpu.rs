//! The memory the speed marks judge by: the system RAM and the GPU's memory
//! from `nvidia-smi` (also on WSL), read once per run, off the UI thread (it
//! rides on the first detection).
//!
//! A machine without `nvidia-smi` is a machine without a GPU: not an error.
//! A failure for any other reason (a timeout, a driver error, an output with
//! no figure) leaves the same marks but comes back as a note, so the picker
//! can say why every model reads `slow`. On Apple Silicon the memory is
//! unified: no `nvidia-smi` runs and the GPU gets its share of the RAM.

use std::{ffi::OsStr, path::Path, process::Stdio, sync::Mutex, time::Duration};

use tokio::process::Command;

use super::ai_detect::{RunFailure, find_on_path, run_capped_why};
use crate::core::ai::speed::{self, Machine};

/// Longest `nvidia-smi` may run: it is a single query, and it rides on the
/// first detection, so a driver that hangs holds it this long at most.
const SMI_TIMEOUT: Duration = Duration::from_secs(2);

/// Where WSL puts `nvidia-smi`, often off the `PATH`.
const WSL_DIR: &str = "/usr/lib/wsl/lib";

/// Most `nvidia-smi` output kept: one line per GPU.
const SMI_CAP: usize = 4096;

/// What reading the GPU gave.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Reading {
    pub vram: Option<u64>,
    pub note: Option<String>,
}

static SMI: Mutex<Option<Reading>> = Mutex::new(None);

/// The machine the marks judge by. `nvidia-smi` is read until it answers (a
/// figure, or not installed); a failure is tried again on the next detection.
pub async fn machine(path: &OsStr) -> Machine {
    let ram = super::hf::total_ram();
    let apple = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let reading = if apple {
        Reading::default()
    } else {
        cached(&SMI, path, SMI_TIMEOUT).await
    };
    machine_of(ram, apple, reading)
}

/// The reading kept in `cache`, else a new one, kept only when it is an
/// answer: a failure (a note) is not.
async fn cached(cache: &Mutex<Option<Reading>>, path: &OsStr, limit: Duration) -> Reading {
    let kept = cache.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(reading) = kept {
        return reading;
    }
    let reading = read(path, limit).await;
    if reading.note.is_none() {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(reading.clone());
    }
    reading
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
    read_with(path, Path::new(WSL_DIR), limit).await
}

/// [`read`], with `wsl` as the folder tried when `path` has no `nvidia-smi`.
async fn read_with(path: &OsStr, wsl: &Path, limit: Duration) -> Reading {
    let Some(program) =
        find_on_path("nvidia-smi", path).or_else(|| find_on_path("nvidia-smi", wsl.as_os_str()))
    else {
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

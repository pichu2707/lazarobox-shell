//! Speed marks: whether a model runs fast, slow or not at all on this
//! machine. Pure.
//!
//! The model size is a byte count: the file size Ollama lists for an
//! installed model, the manifest size on the Sizes screen, and
//! [`hf::model_bytes`] (about Q4_K_M) where only the parameters are known.
//! A model is `Fast` when it fits the GPU's memory with a margin of
//! [`VRAM_PERCENT`] (the rest is the context and the desktop), `Slow` when
//! it fits the RAM by [`hf::fits`] (it runs on the CPU), else `TooBig`.
//! Without a GPU, everything that fits the RAM is `Slow`.

use super::hf;

/// The share of the GPU memory, in percent, a model may take.
const VRAM_PERCENT: u64 = 80;

/// How a model runs on this machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speed {
    Fast,
    Slow,
    TooBig,
}

impl Speed {
    /// The mark text: short, plain ASCII, so it measures the same everywhere.
    pub fn text(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Slow => "slow",
            Self::TooBig => "too big",
        }
    }
}

/// The memory models run in on this machine.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Machine {
    /// The system memory; `None` when the system did not say.
    pub ram: Option<u64>,
    /// The memory of the GPU; `None` without a GPU or when it is not known.
    pub vram: Option<u64>,
    /// Why the GPU could not be read, when it failed for a reason other
    /// than there being no `nvidia-smi`. The marks then assume no GPU.
    pub gpu_note: Option<String>,
}

impl Machine {
    /// The speed of a model of `bytes`; `None` when nothing is known to
    /// judge it by.
    pub fn speed(&self, bytes: u64) -> Option<Speed> {
        let fits_gpu =
            |vram: u64| u128::from(bytes) * 100 <= u128::from(vram) * u128::from(VRAM_PERCENT);
        if self.vram.is_some_and(fits_gpu) {
            return Some(Speed::Fast);
        }
        let ram = self.ram?;
        Some(if hf::fits(bytes, ram) {
            Speed::Slow
        } else {
            Speed::TooBig
        })
    }

    /// The speed of a model of `params` parameters, by the size estimate.
    pub fn speed_of_params(&self, params: u64) -> Option<Speed> {
        self.speed(hf::model_bytes(params))
    }
}

/// The GPU memory in bytes from `nvidia-smi --query-gpu=memory.total
/// --format=csv,noheader,nounits` (one MiB figure a line). The largest GPU:
/// a model runs on one card, and a model that only fits by summing several
/// would be marked fast when the link between them makes it slow.
pub fn parse_vram(out: &str) -> Option<u64> {
    out.lines()
        .filter_map(|line| line.trim().parse::<u64>().ok())
        .max()
        .filter(|&mib| mib > 0)
        .map(|mib| mib * 1024 * 1024)
}

/// The GPU's share of a unified memory (Apple Silicon): macOS lets the GPU
/// wire about two thirds of the memory by default.
pub fn unified_vram(ram: u64) -> u64 {
    ram / 3 * 2
}

#[cfg(test)]
mod tests;

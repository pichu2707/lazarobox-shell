use super::*;

const GB: u64 = 1_000_000_000;
const PS: &[u8] = include_bytes!("../../../../tests/fixtures/ollama/api-ps.json");

fn pc(vram_gb: Option<u64>) -> Machine {
    Machine {
        ram: Some(32 * GB),
        vram: vram_gb.map(|v| v * GB),
        gpu_note: None,
    }
}

#[test]
fn a_fast_model_loaded_on_the_cpu_is_reported_with_its_gpu_share() {
    assert_eq!(gpu_share(PS, "qwen3:14b", &pc(Some(16))), Some(0));
}

#[test]
fn a_model_fully_on_the_gpu_is_not_reported() {
    assert_eq!(gpu_share(PS, "llama3.2:3b", &pc(Some(16))), None);
}

#[test]
fn a_partial_offload_under_half_is_reported() {
    let body = br#"{"models":[{"name":"m:1b","size":1000,"size_vram":400}]}"#;
    assert_eq!(gpu_share(body, "m:1b", &pc_tiny()), Some(40));
}

#[test]
fn half_on_the_gpu_or_more_is_not_reported() {
    let body = br#"{"models":[{"name":"m:1b","size":1000,"size_vram":500}]}"#;
    assert_eq!(gpu_share(body, "m:1b", &pc_tiny()), None);
}

fn pc_tiny() -> Machine {
    pc(Some(1))
}

#[test]
fn a_model_too_big_for_the_gpu_is_not_reported() {
    // 9.9 GB on an 8 GB card: slow is expected, not a fault.
    assert_eq!(gpu_share(PS, "qwen3:14b", &pc(Some(8))), None);
}

#[test]
fn without_a_gpu_nothing_is_reported() {
    assert_eq!(gpu_share(PS, "qwen3:14b", &pc(None)), None);
}

#[test]
fn a_name_without_tag_matches_latest_and_an_unknown_model_is_ignored() {
    let body = br#"{"models":[{"name":"m:latest","size":1000,"size_vram":0}]}"#;
    assert_eq!(gpu_share(body, "m", &pc_tiny()), Some(0));
    assert_eq!(gpu_share(PS, "other:1b", &pc(Some(16))), None);
}

#[test]
fn a_body_that_is_not_ps_is_ignored() {
    assert_eq!(gpu_share(b"not json", "qwen3:14b", &pc(Some(16))), None);
    assert_eq!(
        gpu_share(b"{\"models\":[]}", "qwen3:14b", &pc(Some(16))),
        None
    );
    let zero = br#"{"models":[{"name":"m:1b","size":0,"size_vram":0}]}"#;
    assert_eq!(gpu_share(zero, "m:1b", &pc_tiny()), None);
}

#[test]
fn the_notice_is_fixed_text_with_the_model_and_the_share() {
    assert_eq!(
        notice_for("qwen3:14b", 0, true),
        "ollama runs qwen3:14b on CPU (0% GPU) though it fits the GPU; if no other program is using the GPU, restart Ollama (systemctl restart ollama)"
    );
}

#[test]
fn off_linux_the_notice_does_not_name_systemctl() {
    assert_eq!(
        notice_for("qwen3:14b", 40, false),
        "ollama runs qwen3:14b on CPU (40% GPU) though it fits the GPU; if no other program is using the GPU, restart Ollama"
    );
}

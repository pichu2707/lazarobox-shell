use super::*;

const GB: u64 = 1_000_000_000;

fn pc(ram_gb: u64, vram_gb: Option<u64>) -> Machine {
    Machine {
        ram: Some(ram_gb * GB),
        vram: vram_gb.map(|v| v * GB),
        gpu_note: None,
    }
}

#[test]
fn a_model_that_fits_the_gpu_is_fast() {
    assert_eq!(pc(32, Some(8)).speed(5 * GB), Some(Speed::Fast));
}

#[test]
fn a_model_that_fits_ram_but_not_the_gpu_is_slow() {
    assert_eq!(pc(32, Some(8)).speed(7 * GB), Some(Speed::Slow));
}

#[test]
fn a_model_that_fits_neither_is_too_big() {
    assert_eq!(pc(32, Some(8)).speed(40 * GB), Some(Speed::TooBig));
}

#[test]
fn the_gpu_keeps_a_margin_for_the_context() {
    // 80% of 8 GB is 6.4 GB.
    assert_eq!(pc(32, Some(8)).speed(6_400_000_000), Some(Speed::Fast));
    assert_eq!(pc(32, Some(8)).speed(6_400_000_001), Some(Speed::Slow));
}

#[test]
fn without_a_gpu_all_that_fits_ram_is_slow() {
    assert_eq!(pc(16, None).speed(5 * GB), Some(Speed::Slow));
    assert_eq!(pc(16, None).speed(20 * GB), Some(Speed::TooBig));
}

#[test]
fn a_machine_that_says_nothing_gets_no_mark() {
    assert_eq!(Machine::default().speed(5 * GB), None);
}

#[test]
fn an_unknown_ram_with_a_gpu_marks_only_what_fits_the_gpu() {
    let gpu_only = Machine {
        vram: Some(8 * GB),
        ..Machine::default()
    };
    assert_eq!(gpu_only.speed(5 * GB), Some(Speed::Fast));
    assert_eq!(gpu_only.speed(20 * GB), None);
}

#[test]
fn params_are_judged_by_the_size_estimate() {
    // 8B at Q4_K_M is about 5 GB.
    assert_eq!(pc(32, Some(8)).speed_of_params(8 * GB), Some(Speed::Fast));
    assert_eq!(
        pc(32, Some(8)).speed_of_params(70 * GB),
        Some(Speed::TooBig)
    );
}

#[test]
fn the_vram_is_the_largest_gpu_in_bytes() {
    assert_eq!(parse_vram("8192\n"), Some(8192 * 1024 * 1024));
    assert_eq!(parse_vram("8192\n24576\n"), Some(24576 * 1024 * 1024));
    assert_eq!(parse_vram(" 4096 \r\n"), Some(4096 * 1024 * 1024));
}

#[test]
fn an_unreadable_vram_listing_is_none() {
    assert_eq!(parse_vram(""), None);
    assert_eq!(parse_vram("[N/A]\n"), None);
    assert_eq!(parse_vram("0\n"), None);
}

#[test]
fn unified_memory_gives_the_gpu_two_thirds() {
    assert_eq!(unified_vram(48 * GB), 32 * GB);
}

#[test]
fn unified_memory_marks_a_mid_model_fast() {
    let mac = Machine {
        ram: Some(48 * GB),
        vram: Some(unified_vram(48 * GB)),
        gpu_note: None,
    };
    assert_eq!(mac.speed(20 * GB), Some(Speed::Fast));
    assert_eq!(mac.speed(30 * GB), Some(Speed::Slow));
    assert_eq!(mac.speed(40 * GB), Some(Speed::TooBig));
}

#[test]
fn each_speed_has_a_short_text() {
    assert_eq!(Speed::Fast.text(), "fast");
    assert_eq!(Speed::Slow.text(), "slow");
    assert_eq!(Speed::TooBig.text(), "too big");
}

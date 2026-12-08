use std::path::Path;

use super::*;

const MIB: u64 = 1024 * 1024;

/// A bin dir holding an `nvidia-smi` that runs `body`.
fn smi(body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let text = format!("#!/bin/sh\nPATH=\"$PATH:/usr/bin:/bin\"\n{body}\n");
    crate::runtime::test_script::write_executable_mode(&dir.path().join("nvidia-smi"), text, 0o755);
    dir
}

async fn read_in(dir: &Path, limit: Duration) -> Reading {
    read(dir.as_os_str(), limit).await
}

#[tokio::test]
async fn the_largest_gpu_is_the_vram() {
    let dir = smi("echo 8192; echo 24576");
    let got = read_in(dir.path(), Duration::from_secs(5)).await;
    assert_eq!(
        got,
        Reading {
            vram: Some(24576 * MIB),
            note: None
        }
    );
}

#[tokio::test]
async fn no_nvidia_smi_is_no_gpu_and_not_a_failure() {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert_eq!(
        read_with(dir.path().as_os_str(), dir.path(), Duration::from_secs(1)).await,
        Reading::default()
    );
}

#[tokio::test]
async fn a_driver_error_comes_back_as_a_note() {
    let dir =
        smi("echo 'NVIDIA-SMI has failed because it could not talk to the driver' >&2; exit 9");
    let got = read_in(dir.path(), Duration::from_secs(5)).await;
    assert_eq!(got.vram, None);
    let note = got.note.expect("a note");
    assert!(note.contains("exited 9"), "{note}");
    assert!(note.contains("could not talk to the driver"), "{note}");
}

#[tokio::test]
async fn a_hung_nvidia_smi_is_cut_and_noted() {
    let dir = smi("sleep 30");
    let got = read_in(dir.path(), Duration::from_millis(300)).await;
    assert_eq!(got.vram, None);
    assert!(got.note.unwrap().contains("timed out"));
}

#[tokio::test]
async fn an_output_with_no_figure_is_noted() {
    let dir = smi("echo '[N/A]'");
    let got = read_in(dir.path(), Duration::from_secs(5)).await;
    assert_eq!(got.vram, None);
    assert!(got.note.unwrap().contains("no memory figure"));
}

#[test]
fn a_linux_machine_takes_the_gpu_it_read() {
    let reading = Reading {
        vram: Some(8 * MIB),
        note: None,
    };
    let m = machine_of(Some(100), false, reading);
    assert_eq!((m.ram, m.vram), (Some(100), Some(8 * MIB)));
}

#[test]
fn apple_silicon_gives_the_gpu_a_share_of_the_unified_memory() {
    let m = machine_of(Some(48_000_000_000), true, Reading::default());
    assert_eq!(m.vram, Some(32_000_000_000));
    assert_eq!(machine_of(None, true, Reading::default()).vram, None);
}

#[test]
fn no_gpu_leaves_the_ram_alone() {
    let m = machine_of(Some(100), false, Reading::default());
    assert_eq!((m.ram, m.vram, m.gpu_note), (Some(100), None, None));
}

#[tokio::test]
async fn a_hung_nvidia_smi_never_holds_the_detection_past_two_seconds() {
    let dir = smi("sleep 30");
    let start = std::time::Instant::now();
    let got = read_in(dir.path(), SMI_TIMEOUT).await;
    assert!(got.note.is_some());
    assert!(
        start.elapsed() < Duration::from_millis(2600),
        "{:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn a_failed_read_is_tried_again_and_a_good_one_is_kept() {
    let cache = std::sync::Mutex::new(None);
    let hung = smi("sleep 30");
    let first = cached(&cache, hung.path().as_os_str(), Duration::from_millis(200)).await;
    assert!(first.note.is_some());
    assert!(cache.lock().unwrap().is_none());
    let good = smi("echo 8192");
    let second = cached(&cache, good.path().as_os_str(), Duration::from_secs(5)).await;
    assert_eq!(second.vram, Some(8192 * MIB));
    // Kept: the hung script is not even run now.
    let third = cached(&cache, hung.path().as_os_str(), Duration::from_millis(200)).await;
    assert_eq!(third, second);
}

#[tokio::test]
async fn not_installed_is_kept_as_an_answer() {
    let cache = std::sync::Mutex::new(None);
    let empty = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    cached(&cache, empty.path().as_os_str(), Duration::from_secs(1)).await;
    assert!(cache.lock().unwrap().is_some());
}

#[tokio::test]
async fn nvidia_smi_off_the_path_is_found_in_the_wsl_folder() {
    let empty = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let wsl = smi("echo 4096");
    let got = read_with(empty.path().as_os_str(), wsl.path(), Duration::from_secs(5)).await;
    assert_eq!(got.vram, Some(4096 * MIB));
}

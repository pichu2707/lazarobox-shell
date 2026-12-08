use super::machine_tests::state;
use super::*;
use crate::core::ai::speed::{Machine, Speed};

const GB: u64 = 1_000_000_000;

fn detection(machine: Machine, sizes: &[(&str, u64)]) -> Detection {
    let names: Vec<&str> = sizes.iter().map(|(n, _)| *n).collect();
    Detection {
        engines: vec![state("ollama", Status::Available, &names)],
        ollama_sizes: sizes.iter().map(|(n, s)| ((*n).to_owned(), *s)).collect(),
        machine,
        ..Default::default()
    }
}

fn gpu8() -> Machine {
    Machine {
        ram: Some(32 * GB),
        vram: Some(8 * GB),
        gpu_note: None,
    }
}

fn rows_of(d: &Detection) -> Vec<PickRow> {
    model_rows(
        "ollama",
        Target::Task(Task::Code),
        &AiConfig::default(),
        Some(d),
    )
}

fn mark_of(rows: &[PickRow], label: &str) -> Mark {
    rows.iter().find(|r| r.label == label).unwrap().mark.clone()
}

#[test]
fn installed_models_are_marked_by_the_size_ollama_lists() {
    let d = detection(
        gpu8(),
        &[("a:8b", 5 * GB), ("b:14b", 9 * GB), ("c:70b", 40 * GB)],
    );
    let rows = rows_of(&d);
    assert_eq!(mark_of(&rows, "a:8b"), Mark::Fit(Speed::Fast));
    assert_eq!(mark_of(&rows, "b:14b"), Mark::Fit(Speed::Slow));
    assert_eq!(mark_of(&rows, "c:70b"), Mark::Fit(Speed::TooBig));
}

#[test]
fn without_a_gpu_what_fits_the_ram_is_slow() {
    let machine = Machine {
        vram: None,
        ..gpu8()
    };
    let rows = rows_of(&detection(machine, &[("a:8b", 5 * GB)]));
    assert_eq!(mark_of(&rows, "a:8b"), Mark::Fit(Speed::Slow));
}

#[test]
fn a_machine_that_is_not_known_leaves_the_plain_mark() {
    let rows = rows_of(&detection(Machine::default(), &[("a:8b", 5 * GB)]));
    assert_eq!(mark_of(&rows, "a:8b"), Mark::Downloaded);
}

#[test]
fn a_model_without_a_listed_size_is_judged_by_its_parameters() {
    let mut d = detection(gpu8(), &[("a:8b", 5 * GB)]);
    d.ollama_sizes.clear();
    d.model_facts = vec![crate::core::ai::ModelFacts {
        engine: "ollama",
        name: "a:8b".to_owned(),
        params: Some(8 * GB),
        digest: None,
        tools: crate::core::ai::marks::Tools::Unknown,
        window: None,
        cloud: false,
    }];
    assert_eq!(mark_of(&rows_of(&d), "a:8b"), Mark::Fit(Speed::Fast));
}

#[test]
fn a_model_without_size_or_parameters_leaves_the_plain_mark() {
    let mut d = detection(gpu8(), &[("a:8b", 5 * GB)]);
    d.ollama_sizes.clear();
    assert_eq!(mark_of(&rows_of(&d), "a:8b"), Mark::Downloaded);
}

#[test]
fn a_speed_mark_still_means_installed() {
    assert!(Mark::Fit(Speed::TooBig).is_installed());
    assert!(Mark::Downloaded.is_installed());
    assert!(!Mark::DownloadRequired.is_installed());
}

#[test]
fn a_failed_gpu_read_adds_a_note_to_the_model_level() {
    let machine = Machine {
        vram: None,
        gpu_note: Some("nvidia-smi timed out".to_owned()),
        ..gpu8()
    };
    let rows = rows_of(&detection(machine, &[("a:8b", 5 * GB)]));
    let note = rows
        .iter()
        .find(|r| r.label.contains("nvidia-smi timed out"))
        .expect("the note is listed");
    assert!(!note.enabled);
}

#[test]
fn no_note_without_a_failure() {
    let rows = rows_of(&detection(gpu8(), &[("a:8b", 5 * GB)]));
    assert!(rows.iter().all(|r| !r.label.contains("GPU")));
}

#[test]
fn another_engine_shows_no_gpu_note_and_no_speed_marks() {
    let machine = Machine {
        vram: None,
        gpu_note: Some("nvidia-smi timed out".to_owned()),
        ram: Some(32 * GB),
    };
    let mut d = detection(machine, &[("a:8b", 5 * GB)]);
    d.engines = vec![state("lmstudio", Status::Available, &["a:8b"])];
    let rows = model_rows(
        "lmstudio",
        Target::Task(Task::Code),
        &AiConfig::default(),
        Some(&d),
    );
    assert!(rows.iter().all(|r| !r.label.contains("nvidia-smi")));
    assert_eq!(mark_of(&rows, "a:8b"), Mark::Downloaded);
    let ollama = rows_of(&detection(
        Machine {
            gpu_note: Some("nvidia-smi timed out".to_owned()),
            ..gpu8()
        },
        &[("a:8b", 5 * GB)],
    ));
    assert!(ollama.iter().any(|r| r.label.contains("nvidia-smi")));
    assert_eq!(mark_of(&ollama, "a:8b"), Mark::Fit(Speed::Fast));
}

#[test]
fn a_cloud_model_gets_no_speed_mark() {
    let d = detection(gpu8(), &[("gpt-oss:120b-cloud", 400), ("remote:1b", 400)]);
    let mut d = d;
    d.model_facts = vec![crate::core::ai::ModelFacts {
        engine: "ollama",
        name: "remote:1b".to_owned(),
        params: None,
        digest: None,
        tools: crate::core::ai::marks::Tools::Unknown,
        window: None,
        cloud: true,
    }];
    let rows = rows_of(&d);
    assert_eq!(mark_of(&rows, "gpt-oss:120b-cloud"), Mark::Downloaded);
    assert_eq!(mark_of(&rows, "remote:1b"), Mark::Downloaded);
}

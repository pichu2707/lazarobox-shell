use std::path::{Path, PathBuf};

use toml::Table;

use super::super::{AiConfig, LocalOnlySource, read_with_port_env};
use super::*;

fn read_text(text: &str) -> (AiConfig, Vec<String>) {
    let table: Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let ai = read_with_port_env(&table, &mut problems, None);
    (ai, problems)
}

fn roots(config: &AiConfig) -> Vec<(String, bool)> {
    config
        .projects()
        .iter()
        .map(|p| (p.root().to_owned(), p.local_only()))
        .collect()
}

fn project(root: &str) -> Option<LocalOnlySource> {
    Some(LocalOnlySource::Project {
        root: root.to_owned(),
    })
}

#[test]
fn no_entries_is_the_default_and_reports_nothing() {
    let (config, problems) = read_text("[ai]\nengine = \"ollama\"\n");
    assert!(config.projects().is_empty());
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(config.projects(), read_text("").0.projects());
}

#[test]
fn an_entry_reads_root_and_local_only_with_false_by_default() {
    let (config, problems) = read_text(
        "[[ai.projects]]\nroot = \"/srv/acme\"\nlocal_only = true\n\n\
         [[ai.projects]]\nroot = \"~/clients/beta\"\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        roots(&config),
        vec![
            ("/srv/acme".to_owned(), true),
            ("~/clients/beta".to_owned(), false)
        ]
    );
}

#[test]
fn a_wrong_local_only_fails_closed_with_the_exact_problem() {
    let (config, problems) =
        read_text("[[ai.projects]]\nroot = \"/srv/a\"\nlocal_only = \"yes\"\n");
    assert_eq!(roots(&config), vec![("/srv/a".to_owned(), true)]);
    assert_eq!(
        problems,
        vec![
            "ai.projects[0].local_only: expected true or false \
             (local only is on for this project until this is fixed)"
                .to_owned()
        ]
    );
}

#[test]
fn a_bad_root_skips_the_entry_and_the_others_stay() {
    let text = "[[ai.projects]]\nroot = \"relative/dir\"\nlocal_only = true\n\n\
                [[ai.projects]]\nlocal_only = true\n\n\
                [[ai.projects]]\nroot = 5\n\n\
                [[ai.projects]]\nroot = \"/srv/ok\"\nlocal_only = true\n";
    let (config, problems) = read_text(text);
    assert_eq!(roots(&config), vec![("/srv/ok".to_owned(), true)]);
    assert_eq!(
        problems,
        vec![
            "ai.projects[0].root: expected an absolute path".to_owned(),
            "ai.projects[1].root: expected an absolute path".to_owned(),
            "ai.projects[2].root: expected an absolute path".to_owned(),
        ]
    );
}

#[test]
fn a_wrong_shape_is_reported() {
    let (config, problems) = read_text("[ai]\nprojects = \"x\"\n");
    assert!(config.projects().is_empty());
    assert_eq!(
        problems,
        vec!["ai.projects: expected an array of tables".to_owned()]
    );
    let (_, problems) = read_text("[ai]\nprojects = [1, 2]\n");
    assert_eq!(
        problems,
        vec!["ai.projects: expected an array of tables".to_owned()]
    );
}

#[test]
fn entry_keys_are_known_and_a_stray_one_is_named() {
    let mut problems = Vec::new();
    let known: Table = "[[ai.projects]]\nroot = \"/a\"\nlocal_only = true\n"
        .parse()
        .unwrap();
    crate::core::ai::config::note_unknown_ai_keys(&known, &mut problems);
    assert!(problems.is_empty(), "{problems:?}");
    let stray: Table = "[[ai.projects]]\nroot = \"/a\"\nengines = []\n"
        .parse()
        .unwrap();
    crate::core::ai::config::note_unknown_ai_keys(&stray, &mut problems);
    assert_eq!(
        problems,
        vec!["unknown key: ai.projects[0].engines".to_owned()]
    );
}

#[test]
fn the_rule_takes_the_first_source_and_no_input_loosens() {
    let user = Some(LocalOnlySource::User);
    let both = local_rule(user.clone(), project("/p"));
    assert_eq!(both.by(), Some(&LocalOnlySource::User));
    let only_project = local_rule(None, project("/p"));
    assert_eq!(only_project.by(), project("/p").as_ref());
    assert!(only_project.required());
    let only_user = local_rule(user, None);
    assert!(only_user.required());
    let none = local_rule(None, None);
    assert!(!none.required());
    assert_eq!(none, LocalRule::off());
}

fn config_with(text: &str) -> AiConfig {
    read_text(text).0
}

#[test]
fn the_folder_is_matched_when_equal_or_under_but_not_a_sibling() {
    let config = config_with("[[ai.projects]]\nroot = \"/srv/acme\"\nlocal_only = true\n");
    let m = |p: &str| project_source(config.projects(), Path::new(p));
    assert_eq!(m("/srv/acme"), project("/srv/acme"));
    assert_eq!(m("/srv/acme/api/src"), project("/srv/acme"));
    assert_eq!(m("/srv/acme-two"), None);
    assert_eq!(m("/srv"), None);
    assert_eq!(m("/other"), None);
}

#[test]
fn an_entry_with_local_only_false_is_no_rule_and_any_true_wins() {
    let config = config_with(
        "[[ai.projects]]\nroot = \"/srv\"\nlocal_only = false\n\n\
         [[ai.projects]]\nroot = \"/srv/acme\"\nlocal_only = true\n\n\
         [[ai.projects]]\nroot = \"/srv/acme\"\nlocal_only = true\n",
    );
    let m = |p: &str| project_source(config.projects(), Path::new(p));
    assert_eq!(m("/srv/other"), None);
    assert_eq!(m("/srv/acme/x"), project("/srv/acme"));
}

#[test]
fn resolving_expands_the_tilde_and_matches_a_symlinked_root_by_its_real_path() {
    let mut config = config_with(
        "[[ai.projects]]\nroot = \"~/clients/acme\"\nlocal_only = true\n\n\
         [[ai.projects]]\nroot = \"/link/acme\"\nlocal_only = true\n",
    );
    let canon = |p: &Path| -> Option<PathBuf> {
        p.starts_with("/link").then(|| PathBuf::from("/real/acme"))
    };
    config.resolve_projects(Some(Path::new("/home/u")), &canon);
    let m = |p: &str| project_source(config.projects(), Path::new(p));
    assert_eq!(m("/home/u/clients/acme/src"), project("~/clients/acme"));
    // The chat folder is always resolved: it lies under the real path.
    assert_eq!(m("/real/acme/src"), project("/link/acme"));
    // The literal text still matches, so a root that cannot be resolved never
    // fails open.
    assert_eq!(m("/link/acme/src"), project("/link/acme"));
}

#[test]
fn a_tilde_root_without_a_home_matches_nothing_but_is_kept() {
    let mut config = config_with("[[ai.projects]]\nroot = \"~/a\"\nlocal_only = true\n");
    config.resolve_projects(None, &|_| None);
    assert_eq!(
        project_source(config.projects(), Path::new("/home/u/a")),
        None
    );
    assert_eq!(config.projects().len(), 1);
}

// Review C1: macOS volumes ignore case, so a folder that differs from the
// root only by case is the same folder there.
#[test]
fn a_case_insensitive_comparison_matches_components_without_case() {
    let (place, folder) = (Path::new("/Users/me/Acme"), Path::new("/users/ME/acme/api"));
    assert!(covers(place, folder, true));
    assert!(!covers(place, folder, false));
    assert!(!covers(place, Path::new("/users/me/acme-two"), true));
    assert!(covers(place, Path::new("/Users/me/Acme"), false));
}

// Review W2: a `~` root with no HOME cannot be applied; it is reported, never
// dropped in silence.
#[test]
fn a_tilde_root_without_a_home_is_reported_with_its_index() {
    let mut config = config_with(
        "[[ai.projects]]\nroot = \"/srv/a\"\nlocal_only = true\n\n\
         [[ai.projects]]\nroot = \"~/a\"\nlocal_only = true\n",
    );
    let problems = config.resolve_projects(None, &|_| None);
    assert_eq!(
        problems,
        vec![
            "ai.projects[1].root: ~ needs HOME, which is not set \
             (this entry cannot be applied)"
                .to_owned()
        ]
    );
    let none = config.resolve_projects(Some(Path::new("/home/u")), &|_| None);
    assert!(none.is_empty());
}

// Menu row `This project` (project-engine-policy, P6).
mod menu_row {
    use super::*;

    fn resolved(text: &str) -> AiConfig {
        let (mut config, problems) = read_text(text);
        assert!(problems.is_empty(), "{problems:?}");
        config.resolve_projects(Some(Path::new("/h")), &|_| None);
        config
    }

    #[test]
    fn an_entry_names_a_root_by_its_resolved_place_not_by_its_text() {
        let config = resolved("[[ai.projects]]\nroot = \"~/acme\"\nlocal_only = true\n");
        assert!(config.project_on(Path::new("/h/acme")));
        assert!(
            !config.project_on(Path::new("/h/acme/src")),
            "exact, not under"
        );
        assert!(!config.project_on(Path::new("/h")), "exact, not above");
    }

    #[test]
    fn an_entry_that_says_false_is_not_on() {
        let config = resolved("[[ai.projects]]\nroot = \"/w/a\"\nlocal_only = false\n");
        assert!(!config.project_on(Path::new("/w/a")));
    }

    #[test]
    fn turning_a_root_on_adds_an_entry_written_as_the_absolute_path() {
        let mut config = resolved("");
        config.set_project(Path::new("/w/a"), true);
        assert_eq!(roots(&config), vec![("/w/a".to_owned(), true)]);
        assert!(config.project_on(Path::new("/w/a")));
        assert_eq!(
            project_source(config.projects(), Path::new("/w/a/src")),
            project("/w/a")
        );
    }

    #[test]
    fn turning_on_an_entry_that_says_false_flips_it_and_adds_nothing() {
        let mut config = resolved("[[ai.projects]]\nroot = \"~/a\"\nlocal_only = false\n");
        config.set_project(Path::new("/h/a"), true);
        assert_eq!(roots(&config), vec![("~/a".to_owned(), true)]);
    }

    #[test]
    fn turning_a_root_off_removes_its_entries_and_keeps_the_others() {
        let mut config = resolved(
            "[[ai.projects]]\nroot = \"/w/a\"\nlocal_only = true\n\n\
             [[ai.projects]]\nroot = \"~/b\"\nlocal_only = true\n\n\
             [[ai.projects]]\nroot = \"/w/a\"\nlocal_only = true\n",
        );
        config.set_project(Path::new("/w/a"), false);
        assert_eq!(roots(&config), vec![("~/b".to_owned(), true)]);
        assert!(!config.project_on(Path::new("/w/a")));
        assert!(config.project_on(Path::new("/h/b")));
    }

    #[test]
    fn the_edits_are_the_difference_by_root_as_written() {
        let before = resolved(
            "[[ai.projects]]\nroot = \"~/a\"\nlocal_only = true\n\n\
             [[ai.projects]]\nroot = \"/w/b\"\nlocal_only = false\n",
        );
        assert!(before.project_edits(&before).is_empty());
        let mut after = before.clone();
        after.set_project(Path::new("/h/a"), false);
        after.set_project(Path::new("/w/b"), true);
        after.set_project(Path::new("/w/c"), true);
        assert_eq!(
            after.project_edits(&before),
            vec![
                ConfigEdit::project("~/a", false),
                ConfigEdit::project("/w/b", true),
                ConfigEdit::project("/w/c", true),
            ]
        );
    }

    #[test]
    fn a_flip_there_and_back_writes_nothing() {
        let before = resolved("");
        let mut after = before.clone();
        after.set_project(Path::new("/w/a"), true);
        after.set_project(Path::new("/w/a"), false);
        assert!(after.project_edits(&before).is_empty());
    }
}

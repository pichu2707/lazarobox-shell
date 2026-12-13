use std::{
    cell::RefCell,
    fs,
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, PermissionsExt, symlink},
    },
    path::PathBuf,
};

use super::*;
use crate::{
    core::{
        ai::{
            mcp_catalog::{entry, snippet},
            mcp_secrets::SecretText,
        },
        config_append::digest,
    },
    runtime::secrets_write::{RealFs, Stat},
};

const OLD: &str = "# mine\r\nmouse = false # keep\r\n";
const SECRETS: &str = "# values\n[clarity]\nCLARITY_API_TOKEN = \"a\"\n";
const NAMES: [&str; 1] = ["gsc"];

fn snippets() -> String {
    snippet(entry("gsc").unwrap())
}

/// A temp config folder, never the user's own.
struct Lab {
    _root: tempfile::TempDir,
    dir: PathBuf,
}

fn lab() -> Lab {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("lazarobox");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    Lab { _root: root, dir }
}

impl Lab {
    fn config(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn secrets(&self) -> PathBuf {
        self.dir.join("secrets.toml")
    }

    fn put(&self, path: &Path, text: &str, mode: u32) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(&self, path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o7777
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The append, with the plan shown on `shown` (`None`: no file).
    fn append(&self, shown: Option<&str>) -> Result<bool, AppendRefusal> {
        self.append_fs(&RealFs, shown)
    }

    fn append_fs(&self, fs: &impl SaveFs, shown: Option<&str>) -> Result<bool, AppendRefusal> {
        let expected = shown.map(|text| digest(text.as_bytes()));
        append_with(
            fs,
            Some(&self.config()),
            expected.as_ref(),
            &snippets(),
            &NAMES,
        )
    }

    /// `config.toml` holds `bytes` and nothing else is in the folder.
    fn assert_untouched(&self, bytes: &str) {
        assert_eq!(self.read("config.toml"), bytes);
        assert_eq!(self.names(), ["config.toml"]);
    }
}

// S4: the old bytes stay, the backup equals them, the mode is kept.
#[test]
fn the_append_keeps_the_old_bytes_backs_them_up_and_keeps_the_mode() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    assert_eq!(lab.append(Some(OLD)), Ok(true));
    let new = lab.read("config.toml");
    assert_eq!(
        new,
        format!("{OLD}\r\n{}", snippets().replace('\n', "\r\n"))
    );
    assert_eq!(lab.read("config.toml.bak"), OLD);
    assert_eq!(lab.mode(&lab.config()), 0o644);
    assert_eq!(lab.names(), ["config.toml", "config.toml.bak"]);
}

#[test]
fn a_missing_file_is_created_0600_without_a_backup() {
    let lab = lab();
    assert_eq!(lab.append(None), Ok(false));
    assert_eq!(lab.read("config.toml"), snippets());
    assert_eq!(lab.mode(&lab.config()), 0o600);
    assert_eq!(lab.names(), ["config.toml"]);
}

#[test]
fn a_symlinked_file_is_refused_and_nothing_changes() {
    let lab = lab();
    let real = lab._root.path().join("elsewhere.toml");
    lab.put(&real, OLD, 0o644);
    symlink(&real, lab.config()).unwrap();
    let refusal = lab.append(Some(OLD)).unwrap_err();
    assert_eq!(refusal, AppendRefusal::File(Refusal::FileSymlink));
    assert_eq!(
        refusal.notice(),
        "config.toml is a symlink; edit it by hand"
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), OLD);
    assert!(fs::symlink_metadata(lab.config()).unwrap().is_symlink());
}

#[test]
fn a_symlinked_folder_is_refused() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    let link = lab._root.path().join("link");
    symlink(&lab.dir, &link).unwrap();
    let out = append_with(
        &RealFs,
        Some(&link.join("config.toml")),
        Some(&digest(OLD.as_bytes())),
        &snippets(),
        &NAMES,
    );
    assert_eq!(out, Err(AppendRefusal::File(Refusal::FolderSymlink)));
    lab.assert_untouched(OLD);
}

#[test]
fn a_file_or_folder_others_can_write_is_refused() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o664);
    let refusal = lab.append(Some(OLD)).unwrap_err();
    assert_eq!(
        refusal,
        AppendRefusal::File(Refusal::FileWritable(lab.config()))
    );
    assert!(
        refusal.notice().contains("chmod go-w"),
        "{}",
        refusal.notice()
    );
    lab.assert_untouched(OLD);
    assert_eq!(lab.mode(&lab.config()), 0o664);
    lab.put(&lab.config(), OLD, 0o644);
    fs::set_permissions(&lab.dir, fs::Permissions::from_mode(0o770)).unwrap();
    assert!(matches!(
        lab.append(Some(OLD)),
        Err(AppendRefusal::File(Refusal::FolderWritable(_)))
    ));
    lab.assert_untouched(OLD);
}

#[test]
fn a_hard_linked_or_read_only_file_is_refused() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    fs::hard_link(lab.config(), lab._root.path().join("other")).unwrap();
    assert_eq!(
        lab.append(Some(OLD)),
        Err(AppendRefusal::File(Refusal::HardLinked))
    );
    lab.assert_untouched(OLD);
    let lab = super::tests::lab();
    lab.put(&lab.config(), OLD, 0o444);
    assert!(matches!(
        lab.append(Some(OLD)),
        Err(AppendRefusal::File(Refusal::ReadOnly(_)))
    ));
    lab.assert_untouched(OLD);
}

// S4: a file that is not the one the plan was shown with is never written.
#[test]
fn a_file_changed_since_the_plan_was_shown_is_refused() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    let changed = Err(AppendRefusal::File(Refusal::Changed));
    assert_eq!(lab.append(Some("mouse = true\n")), changed);
    // Shown missing, now present.
    assert_eq!(lab.append(None), changed);
    lab.assert_untouched(OLD);
    // Shown present, now missing.
    let lab = super::tests::lab();
    assert_eq!(lab.append(Some(OLD)), changed);
    assert!(lab.names().is_empty());
    assert_eq!(
        AppendRefusal::File(Refusal::Changed).notice(),
        "config.toml changed on disk; nothing was saved, try again"
    );
}

#[test]
fn a_parse_refusal_writes_nothing() {
    let lab = lab();
    let inline = "[ai.mcp]\nservers = []\n";
    lab.put(&lab.config(), inline, 0o644);
    assert_eq!(lab.append(Some(inline)), Err(AppendRefusal::WouldBreak));
    lab.assert_untouched(inline);
}

/// The real I/O with fixed temporary names.
#[derive(Default)]
struct NamedFs {
    names: RefCell<Vec<u64>>,
}

impl SaveFs for NamedFs {
    fn euid(&self) -> u32 {
        RealFs.euid()
    }
    fn random(&self) -> u64 {
        let mut names = self.names.borrow_mut();
        if names.is_empty() {
            RealFs.random()
        } else {
            names.remove(0)
        }
    }
    fn open_dir(&self, path: &Path) -> std::io::Result<OwnedFd> {
        RealFs.open_dir(path)
    }
    fn fstat(&self, fd: &OwnedFd) -> std::io::Result<Stat> {
        RealFs.fstat(fd)
    }
    fn open_read(&self, dir: &OwnedFd, name: &str) -> std::io::Result<OwnedFd> {
        RealFs.open_read(dir, name)
    }
    fn read(&self, fd: &OwnedFd, max: u64) -> std::io::Result<Vec<u8>> {
        RealFs.read(fd, max)
    }
    fn stat_at(&self, dir: &OwnedFd, name: &str) -> std::io::Result<Stat> {
        RealFs.stat_at(dir, name)
    }
    fn create_excl(&self, dir: &OwnedFd, name: &str) -> std::io::Result<OwnedFd> {
        RealFs.create_excl(dir, name)
    }
    fn private(&self, fd: &OwnedFd) -> std::io::Result<()> {
        RealFs.private(fd)
    }
    fn write_all(&self, fd: &OwnedFd, bytes: &[u8]) -> std::io::Result<()> {
        RealFs.write_all(fd, bytes)
    }
    fn fsync(&self, fd: &OwnedFd) -> std::io::Result<()> {
        RealFs.fsync(fd)
    }
    fn rename(&self, dir: &OwnedFd, from: &str, to: &str) -> std::io::Result<()> {
        RealFs.rename(dir, from, to)
    }
    fn unlink(&self, dir: &OwnedFd, name: &str) -> std::io::Result<()> {
        RealFs.unlink(dir, name)
    }
}

#[test]
fn three_taken_temporary_names_refuse_the_append() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    let pid = std::process::id();
    let mut taken = Vec::new();
    for n in 1..=3u64 {
        let name = format!(".config.toml.{pid}.{n:016x}.tmp");
        fs::write(lab.dir.join(&name), "planted").unwrap();
        taken.push(name);
    }
    let fs = NamedFs {
        names: RefCell::new(vec![1, 2, 3]),
    };
    assert_eq!(
        lab.append_fs(&fs, Some(OLD)),
        Err(AppendRefusal::File(Refusal::TempExists))
    );
    assert_eq!(lab.read("config.toml"), OLD);
    for name in taken {
        assert_eq!(lab.read(&name), "planted");
    }
}

fn write(values: &[(&'static str, &'static str, &str)], shown: Option<&str>) -> Connect {
    Connect {
        set: values
            .iter()
            .map(|(table, name, value)| {
                let mut text = SecretText::new();
                text.push_str(value);
                (*table, *name, text)
            })
            .collect(),
        snippets: snippets(),
        names: NAMES.to_vec(),
        expected: shown.map(|text| digest(text.as_bytes())),
    }
}

const VALUES: [(&str, &str, &str); 3] = [
    ("gsc", "GSC_SKIP_OAUTH", "true"),
    ("gsc", "GSC_CONFIG_DIR", "/home/ana/.config/gsc"),
    ("clarity", "CLARITY_API_TOKEN", "s3cret-value"),
];

// S4: several values in one save, one backup generation, then the append.
#[test]
fn connect_saves_every_value_in_one_write_then_appends() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    lab.put(&lab.secrets(), SECRETS, 0o600);
    let done = connect_with(&RealFs, Some(&lab.secrets()), &write(&VALUES, Some(OLD)));
    assert!(matches!(done, Connected::Done(_)), "{done:?}");
    assert_eq!(lab.read("secrets.toml.bak"), SECRETS);
    let secrets = lab.read("secrets.toml");
    assert!(secrets.starts_with("# values\n"), "{secrets:?}");
    for (_, name, value) in VALUES {
        assert!(secrets.contains(&format!("{name} = \"{value}\"")), "{name}");
    }
    assert_eq!(lab.mode(&lab.secrets()), 0o600);
    assert_eq!(lab.read("config.toml.bak"), OLD);
    assert_eq!(
        lab.names(),
        [
            "config.toml",
            "config.toml.bak",
            "secrets.toml",
            "secrets.toml.bak"
        ]
    );
    let notice = done.notice();
    assert!(
        notice.contains("gsc") && !notice.contains('\n'),
        "{notice:?}"
    );
    assert!(!notice.contains("s3cret-value"), "{notice:?}");
}

#[test]
fn a_refused_value_writes_nothing_at_all() {
    let lab = lab();
    lab.put(&lab.config(), OLD, 0o644);
    lab.put(&lab.secrets(), SECRETS, 0o644);
    let done = connect_with(&RealFs, Some(&lab.secrets()), &write(&VALUES, Some(OLD)));
    assert!(matches!(done, Connected::Refused(_)), "{done:?}");
    assert!(done.notice().contains("nothing was written"), "{done:?}");
    assert_eq!(lab.read("config.toml"), OLD);
    assert_eq!(lab.read("secrets.toml"), SECRETS);
    assert_eq!(lab.names(), ["config.toml", "secrets.toml"]);
}

// The values stay saved and the notice says the entries were not added.
#[test]
fn a_refused_append_after_the_save_says_the_values_stay_saved() {
    let lab = lab();
    let inline = "ai.mcp.servers = []\n";
    lab.put(&lab.config(), inline, 0o644);
    lab.put(&lab.secrets(), SECRETS, 0o600);
    let done = connect_with(&RealFs, Some(&lab.secrets()), &write(&VALUES, Some(inline)));
    assert!(matches!(done, Connected::ValuesOnly(_)), "{done:?}");
    let notice = done.notice();
    assert!(
        notice.contains("saved 3 values") && notice.contains("paste"),
        "{notice:?}"
    );
    assert!(notice.contains(", but gsc was not added: "), "{notice:?}");
    assert!(!notice.contains('\n') && !notice.contains("s3cret-value"));
    assert_eq!(lab.read("config.toml"), inline);
    assert!(lab.read("secrets.toml").contains("s3cret-value"));

    // Two entries: "were".
    let lab = self::lab();
    lab.put(&lab.config(), inline, 0o644);
    lab.put(&lab.secrets(), SECRETS, 0o600);
    let both = Connect {
        snippets: format!(
            "{}\n{}",
            snippet(entry("gsc").unwrap()),
            snippet(entry("google").unwrap())
        ),
        names: vec!["gsc", "google"],
        ..write(&VALUES, Some(inline))
    };
    let done = connect_with(&RealFs, Some(&lab.secrets()), &both);
    let notice = done.notice();
    assert!(
        notice.contains(", but gsc, google were not added: "),
        "{notice:?}"
    );
}

#[test]
fn no_values_to_set_writes_only_the_config() {
    let lab = lab();
    let done = connect_with(&RealFs, Some(&lab.secrets()), &write(&[], None));
    assert!(matches!(done, Connected::Done(_)), "{done:?}");
    assert_eq!(lab.names(), ["config.toml"]);
}

#[test]
fn no_config_folder_writes_nothing() {
    let done = connect_with(&RealFs, None, &write(&VALUES, None));
    assert!(matches!(done, Connected::Refused(_)), "{done:?}");
    assert!(!done.notice().contains('\n'));
}

const TWO: &str = "# mine\n[[ai.mcp.servers]]\nname = \"gsc\"\ncommand = \"uvx\"\n\n[[ai.mcp.servers]]\nname = \"ga4\"\ncommand = \"g\"\n";

impl Lab {
    fn approve_fs(
        &self,
        fs: &impl SaveFs,
        shown: Option<&str>,
        level: McpApproval,
    ) -> Result<bool, AppendRefusal> {
        let expected = shown.map(|text| digest(text.as_bytes()));
        edit_approval_with(fs, Some(&self.config()), expected.as_ref(), "gsc", level)
    }

    fn approve(&self, shown: Option<&str>, level: McpApproval) -> Result<bool, AppendRefusal> {
        self.approve_fs(&RealFs, shown, level)
    }
}

// mcp-connect: Confirmed change adds the key (backup, mode, notice)
#[test]
fn an_approval_change_backs_up_the_old_bytes_and_keeps_the_mode() {
    let lab = lab();
    lab.put(&lab.config(), TWO, 0o644);
    assert_eq!(lab.approve(Some(TWO), McpApproval::Reads), Ok(true));
    assert_eq!(
        lab.read("config.toml"),
        TWO.replace(
            "command = \"uvx\"\n",
            "command = \"uvx\"\napproval = \"reads\"\n"
        )
    );
    assert_eq!(lab.read("config.toml.bak"), TWO);
    assert_eq!(lab.mode(&lab.config()), 0o644);
    assert_eq!(lab.names(), ["config.toml", "config.toml.bak"]);
    assert_eq!(
        approval_notice("gsc", McpApproval::Reads, Ok(true)),
        Ok("approval: gsc → reads · restart · config.toml.bak".to_owned())
    );
}

// mcp-connect: the success notice fits the footer of the 60-column popup.
#[test]
fn the_success_notice_fits_the_popup_footer_for_every_catalog_server() {
    // The footer is a space and the notice, clipped to the popup's inner width.
    let room = usize::from(crate::core::menu::WANT_WIDTH_AI) - 2 - 1;
    for entry in crate::core::ai::mcp_catalog::entries() {
        for level in [McpApproval::Ask, McpApproval::Reads, McpApproval::All] {
            let notice = approval_notice(entry.id, level, Ok(true)).unwrap();
            assert!(notice.chars().count() <= room, "{notice}");
            assert!(
                notice.contains(BACKUP) && notice.contains("restart"),
                "{notice}"
            );
        }
    }
}

// mcp-connect: The change is refused without a write
#[test]
fn every_refusal_leaves_the_file_and_no_backup() {
    let level = McpApproval::All;
    let lab = lab();
    // Changed on disk, and entry removed after the screen was shown.
    lab.put(&lab.config(), TWO, 0o644);
    assert_eq!(
        lab.approve(Some("mouse = true\n"), level),
        Err(AppendRefusal::File(Refusal::Changed))
    );
    lab.assert_untouched(TWO);
    let gone = "mouse = true\n";
    lab.put(&lab.config(), gone, 0o644);
    assert_eq!(
        lab.approve(Some(gone), level),
        Err(AppendRefusal::NotDeclared("gsc".into()))
    );
    lab.assert_untouched(gone);
    // Not valid TOML, an inline list, read-only, group-writable, too large.
    for bad in ["[broken\n", "[ai.mcp]\nservers = []\n"] {
        lab.put(&lab.config(), bad, 0o644);
        assert!(lab.approve(Some(bad), level).is_err(), "{bad:?}");
        lab.assert_untouched(bad);
    }
    lab.put(&lab.config(), TWO, 0o444);
    assert!(matches!(
        lab.approve(Some(TWO), level),
        Err(AppendRefusal::File(Refusal::ReadOnly(_)))
    ));
    lab.assert_untouched(TWO);
    fs::set_permissions(lab.config(), fs::Permissions::from_mode(0o644)).unwrap();
    let big = format!("# {}\n{TWO}", "x".repeat(MAX_BYTES as usize));
    lab.put(&lab.config(), &big, 0o644);
    assert_eq!(
        lab.approve(Some(&big), level),
        Err(AppendRefusal::File(Refusal::TooLarge))
    );
    lab.assert_untouched(&big);
    // A symlink.
    let lab = super::tests::lab();
    let real = lab._root.path().join("elsewhere.toml");
    lab.put(&real, TWO, 0o644);
    symlink(&real, lab.config()).unwrap();
    assert_eq!(
        lab.approve(Some(TWO), level),
        Err(AppendRefusal::File(Refusal::FileSymlink))
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), TWO);
    // A missing file.
    let lab = super::tests::lab();
    assert!(lab.approve(None, level).is_err());
    assert!(lab.names().is_empty());
    assert_eq!(
        approval_notice("gsc", level, Err(AppendRefusal::Twice)),
        Err("approval: gsc declared twice \u{b7} set by hand".to_owned())
    );
}

// mcp-connect: every refusal fits the footer too, its cause before any detail.
#[test]
fn every_refusal_notice_fits_the_popup_footer_for_the_longest_server() {
    use std::{io::ErrorKind, path::PathBuf};
    let room = usize::from(crate::core::menu::WANT_WIDTH_AI) - 2 - 1;
    let longest = crate::core::ai::mcp_catalog::entries()
        .iter()
        .map(|e| e.id)
        .max_by_key(|id| id.len())
        .unwrap();
    let path = || PathBuf::from("/home/someone/.config/lazarobox/config.toml");
    let all = [
        AppendRefusal::NotToml(123_456),
        AppendRefusal::WouldBreak,
        AppendRefusal::ServersDiffer,
        AppendRefusal::NotDeclared(longest.to_owned()),
        AppendRefusal::Limited(longest.to_owned()),
        AppendRefusal::Twice,
        AppendRefusal::Inline,
        AppendRefusal::NotPlain(longest.to_owned()),
        AppendRefusal::Unchanged,
        AppendRefusal::File(Refusal::Changed),
        AppendRefusal::File(Refusal::TooLarge),
        AppendRefusal::File(Refusal::Unreadable),
        AppendRefusal::File(Refusal::ReadOnly(path())),
        AppendRefusal::File(Refusal::FileSymlink),
        AppendRefusal::File(Refusal::NotRegular),
        AppendRefusal::File(Refusal::FileOwner),
        AppendRefusal::File(Refusal::HardLinked),
        AppendRefusal::File(Refusal::FileMode(path())),
        AppendRefusal::File(Refusal::FileWritable(path())),
        AppendRefusal::File(Refusal::NoFolder),
        AppendRefusal::File(Refusal::FolderSymlink),
        AppendRefusal::File(Refusal::FolderOwner),
        AppendRefusal::File(Refusal::FolderWritable(path())),
        AppendRefusal::File(Refusal::Io(ErrorKind::PermissionDenied)),
        AppendRefusal::File(Refusal::TempExists),
        AppendRefusal::File(Refusal::BackupUnsafe),
        AppendRefusal::File(Refusal::NoBackup),
        AppendRefusal::File(Refusal::Exists),
    ];
    for refusal in all {
        let notice = approval_notice(longest, McpApproval::Reads, Err(refusal)).unwrap_err();
        assert!(notice.starts_with("approval: "), "{notice}");
        assert!(notice.chars().count() <= room, "{notice}");
    }
    // A config problem has no bound: only its detail may be cut.
    let problem = AppendRefusal::WouldProblem("x".repeat(200));
    let notice = approval_notice(longest, McpApproval::Reads, Err(problem)).unwrap_err();
    assert!(
        notice.starts_with("approval: edit adds a config problem \u{b7} "),
        "{notice}"
    );
    let changed = AppendRefusal::File(Refusal::Changed);
    assert_eq!(
        approval_notice("gsc", McpApproval::Ask, Err(changed)),
        Err("approval: changed on disk \u{b7} nothing written".to_owned())
    );
}

/// The real I/O with one step made to fail.
struct Failing(&'static str);

impl SaveFs for Failing {
    fn euid(&self) -> u32 {
        RealFs.euid()
    }
    fn random(&self) -> u64 {
        RealFs.random()
    }
    fn open_dir(&self, path: &Path) -> std::io::Result<OwnedFd> {
        RealFs.open_dir(path)
    }
    fn fstat(&self, fd: &OwnedFd) -> std::io::Result<Stat> {
        RealFs.fstat(fd)
    }
    fn open_read(&self, dir: &OwnedFd, name: &str) -> std::io::Result<OwnedFd> {
        RealFs.open_read(dir, name)
    }
    fn read(&self, fd: &OwnedFd, max: u64) -> std::io::Result<Vec<u8>> {
        RealFs.read(fd, max)
    }
    fn stat_at(&self, dir: &OwnedFd, name: &str) -> std::io::Result<Stat> {
        RealFs.stat_at(dir, name)
    }
    fn create_excl(&self, dir: &OwnedFd, name: &str) -> std::io::Result<OwnedFd> {
        RealFs.create_excl(dir, name)
    }
    fn private(&self, fd: &OwnedFd) -> std::io::Result<()> {
        RealFs.private(fd)
    }
    fn write_all(&self, fd: &OwnedFd, bytes: &[u8]) -> std::io::Result<()> {
        if self.0 == "write" {
            return Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
        }
        RealFs.write_all(fd, bytes)
    }
    fn fsync(&self, fd: &OwnedFd) -> std::io::Result<()> {
        if self.0 == "fsync" {
            return Err(std::io::Error::from(std::io::ErrorKind::Other));
        }
        RealFs.fsync(fd)
    }
    fn rename(&self, dir: &OwnedFd, from: &str, to: &str) -> std::io::Result<()> {
        if self.0 == "rename" && to == "config.toml" {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        RealFs.rename(dir, from, to)
    }
    fn unlink(&self, dir: &OwnedFd, name: &str) -> std::io::Result<()> {
        RealFs.unlink(dir, name)
    }
}

#[test]
fn a_failing_write_fsync_or_rename_leaves_the_original() {
    for step in ["write", "fsync", "rename"] {
        let lab = lab();
        lab.put(&lab.config(), TWO, 0o644);
        let out = lab.approve_fs(&Failing(step), Some(TWO), McpApproval::All);
        assert!(out.is_err(), "{step}");
        assert_eq!(lab.read("config.toml"), TWO, "{step}");
        assert!(
            lab.names()
                .iter()
                .all(|n| n == "config.toml" || n == "config.toml.bak"),
            "{step}: {:?}",
            lab.names()
        );
    }
}

// P6 "save as": the entry is appended to what the file holds now, the old
// bytes are backed up and the mode is kept.
fn reviewer() -> Loadout {
    let json = serde_json::json!({"families": ["read", "search"]});
    match crate::core::ai::loadout::parse::decode(&json) {
        crate::core::ai::loadout::Saved::Ref(crate::core::ai::loadout::LoadoutRef::Inline(l)) => l,
        other => panic!("{other:?}"),
    }
}

const WITH_KIT: &str = "# mine\nmouse = false # keep\n";

#[test]
fn a_kit_is_appended_with_a_backup_and_the_mode_kept() {
    let lab = lab();
    lab.put(&lab.config(), WITH_KIT, 0o644);
    let done = save_kit_with(&RealFs, Some(&lab.config()), "reviewer", &reviewer());
    assert_eq!(done, Ok(true));
    assert_eq!(
        lab.read("config.toml"),
        format!(
            "{WITH_KIT}\n[[ai.agent_kits]]\nname = \"reviewer\"\nfamilies = [\"read\", \"search\"]\n"
        )
    );
    assert_eq!(lab.read("config.toml.bak"), WITH_KIT);
    assert_eq!(lab.mode(&lab.config()), 0o644);
    assert_eq!(lab.names(), ["config.toml", "config.toml.bak"]);
}

#[test]
fn a_kit_in_a_missing_file_makes_it_0600_without_a_backup() {
    let lab = lab();
    let done = save_kit_with(&RealFs, Some(&lab.config()), "reviewer", &reviewer());
    assert_eq!(done, Ok(false));
    assert!(
        lab.read("config.toml")
            .starts_with("[[ai.agent_kits]]\nname = \"reviewer\"")
    );
    assert_eq!(lab.mode(&lab.config()), 0o600);
    assert_eq!(lab.names(), ["config.toml"]);
}

#[test]
fn a_taken_name_or_a_symlinked_file_writes_nothing() {
    let lab = lab();
    let once = "[[ai.agent_kits]]\nname = \"reviewer\"\n";
    lab.put(&lab.config(), once, 0o644);
    let done = save_kit_with(&RealFs, Some(&lab.config()), "reviewer", &reviewer());
    assert_eq!(done, Err(AppendRefusal::KitTaken("reviewer".to_owned())));
    lab.assert_untouched(once);
    let real = lab._root.path().join("elsewhere.toml");
    lab.put(&real, WITH_KIT, 0o644);
    fs::remove_file(lab.config()).unwrap();
    symlink(&real, lab.config()).unwrap();
    let done = save_kit_with(&RealFs, Some(&lab.config()), "reviewer", &reviewer());
    assert_eq!(done, Err(AppendRefusal::File(Refusal::FileSymlink)));
    assert_eq!(fs::read_to_string(&real).unwrap(), WITH_KIT);
    // No config folder at all.
    assert_eq!(
        save_kit_with(&RealFs, None, "reviewer", &reviewer()),
        Err(AppendRefusal::File(Refusal::NoFolder))
    );
}

#[test]
fn the_notice_names_the_kit_and_the_backup_and_never_a_value() {
    let ok = kit_notice("reviewer", Ok(true)).unwrap();
    assert!(
        ok.contains("reviewer") && ok.contains("config.toml.bak"),
        "{ok}"
    );
    let fresh = kit_notice("reviewer", Ok(false)).unwrap();
    assert!(
        fresh.contains("reviewer") && !fresh.contains(".bak"),
        "{fresh}"
    );
    let no = kit_notice(
        "reviewer",
        Err(AppendRefusal::KitTaken("reviewer".to_owned())),
    );
    assert_eq!(
        no,
        Err(
            "loadout: config.toml already has a loadout named reviewer; nothing was written"
                .to_owned()
        )
    );
}

// The mode the file had stays after a kit is appended, whatever it was.
#[test]
fn a_kit_append_keeps_the_mode_the_file_had() {
    for mode in [0o600, 0o640, 0o644] {
        let lab = lab();
        lab.put(&lab.config(), WITH_KIT, mode);
        let done = save_kit_with(&RealFs, Some(&lab.config()), "reviewer", &reviewer());
        assert_eq!(done, Ok(true), "{mode:o}");
        assert_eq!(lab.mode(&lab.config()), mode, "{mode:o}");
    }
}

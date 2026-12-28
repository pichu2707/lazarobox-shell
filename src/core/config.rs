//! User configuration (`config.toml`). Pure: parsing and defaults only; the
//! file lookup and read live at the runtime edge.

use std::{
    borrow::Cow,
    ffi::OsString,
    fmt,
    io::{self, ErrorKind},
    num::NonZeroU16,
    path::{Path, PathBuf},
};

use toml::{Table, Value};

use super::ai::{
    self,
    config::{AiConfig, ApprovalMode, Task, ToolToggle},
};
pub use super::build_jobs::BuildJobs;
use super::colors::{self, THEME_KEYS, THEME_TABLE, ThemeColors};

/// Which edge of the screen a bar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BarPosition {
    Top,
    #[default]
    Bottom,
}

/// Where the statusline and the tab bar go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BarPositions {
    pub statusline: BarPosition,
    pub tabbar: BarPosition,
}

impl Default for BarPositions {
    fn default() -> Self {
        Self {
            statusline: BarPosition::Bottom,
            tabbar: BarPosition::Top,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    pub bars: BarPositions,
    /// Whether the host terminal reports the mouse wheel to the shell
    /// (default on; `mouse = false` leaves the terminal's own handling).
    pub mouse: bool,
    /// Whether a background check may ask crates.io for a newer version
    /// (default on; `[updates] check = false` makes no network call at all).
    pub update_check: bool,
    /// Whether the chat may ask, once in a while, for a GitHub star (default
    /// on; `[notices] star = false` turns off the prompt and its `gh` check).
    pub star_notice: bool,
    /// Whether the task board blinks for an agent that needs the user
    /// (default on; `[notices] blink = false` leaves the marks still).
    pub blink: bool,
    /// How many compile jobs a new pane shell is told to run (`[build]
    /// jobs`, default `auto`).
    pub build_jobs: BuildJobs,
    /// The colors set in `[theme]`; a role left out keeps its default.
    pub theme: ThemeColors,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bars: BarPositions::default(),
            mouse: true,
            update_check: true,
            star_notice: true,
            blink: true,
            build_jobs: BuildJobs::Auto,
            theme: ThemeColors::default(),
        }
    }
}

/// One changed, menu-owned key to write back to `config.toml`:
/// `[table] key = "value"`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigEdit {
    pub table: &'static str,
    pub key: &'static str,
    pub value: Cow<'static, str>,
}

impl ConfigEdit {
    /// An edit of an owned memory flag (`ai.memory.enabled`, `.acknowledged`
    /// or `.local`).
    pub fn memory_flag(key: &'static str, on: bool) -> Self {
        Self {
            table: MEMORY_TABLE,
            key,
            value: Cow::Borrowed(if on { "true" } else { "false" }),
        }
    }

    /// The `ai.tools.enabled` edit: the only key the menu writes about the
    /// agent tools. `ai.mcp.*` is never written by the menu.
    pub fn tools_flag(on: bool) -> Self {
        Self {
            table: TOOLS_TABLE,
            key: "enabled",
            value: Cow::Borrowed(if on { "true" } else { "false" }),
        }
    }

    /// The edit of one coding-tools family switch (`ai.tools.<key>`): a
    /// boolean, written only when the menu changed it.
    pub fn toggle(toggle: ToolToggle, on: bool) -> Self {
        Self {
            table: TOOLS_TABLE,
            key: toggle.key(),
            value: Cow::Borrowed(if on { "true" } else { "false" }),
        }
    }

    /// The `ai.tools.approval` edit: a string, `ask` or `run`, written even
    /// when it equals the default.
    pub fn approval(mode: ApprovalMode) -> Self {
        Self {
            table: TOOLS_TABLE,
            key: "approval",
            value: Cow::Borrowed(mode.id()),
        }
    }

    /// The menu's `This project` row: turn the `[[ai.projects]]` entry that
    /// names `root` (as written) on or off. Not a key edit: the entry is an
    /// array-of-tables item, handled by `apply_edit`.
    pub fn project(root: &str, on: bool) -> Self {
        Self {
            table: PROJECTS_TABLE,
            key: if on { PROJECT_ON } else { PROJECT_OFF },
            value: Cow::Owned(root.to_owned()),
        }
    }

    /// Whether this is a [`ConfigEdit::project`] edit.
    pub fn is_project(&self) -> bool {
        self.table == PROJECTS_TABLE
    }

    /// The one rewrite made on load: `ai.tools.approval` back to `"ask"` in a
    /// file that still holds the removed `"auto"` (design D13). It lives here
    /// so the runtime never names the approval mode (design D19).
    pub fn approval_ask() -> Self {
        Self::approval(ApprovalMode::Ask)
    }

    /// An edit of an owned orchestrator flag (`ai.orchestrator.enabled` or
    /// `.acknowledged`). `worker_timeout_secs` is owned but never edited.
    pub fn orchestrator_flag(key: &'static str, on: bool) -> Self {
        Self {
            table: ORCHESTRATOR_TABLE,
            key,
            value: Cow::Borrowed(if on { "true" } else { "false" }),
        }
    }

    /// Whether the edit deletes its key instead of writing it: a cleared
    /// `orchestrate`, `simple` or judge slot is absent from the file, not a pair of empty
    /// strings.
    pub fn is_removal(&self) -> bool {
        (Task::ALL
            .iter()
            .any(|task| task.removable() && task.table() == self.table)
            || (self.table == USAGE_TABLE && self.is_limit()))
            && self.value.is_empty()
    }

    /// Whether the key is one of the usage limits, which are off when absent.
    fn is_limit(&self) -> bool {
        matches!(self.key, "turn_tokens" | "day_tokens" | "day_usd")
    }

    /// Whether the key is a TOML float (`ai.usage.day_usd`).
    pub fn is_float(&self) -> bool {
        self.table == USAGE_TABLE && self.key == "day_usd"
    }

    /// Whether the key is a TOML integer (written as a number, not as a
    /// string): `ai.servers.llamacpp.idle_minutes`, the usage token limits
    /// and `build.jobs` (whose `auto` stays a string).
    pub fn is_integer(&self) -> bool {
        (self.table == LLAMACPP_TABLE && self.key == "idle_minutes")
            || (self.table == USAGE_TABLE && matches!(self.key, "turn_tokens" | "day_tokens"))
            || (self.table == BUILD_TABLE && self.key == "jobs")
    }

    /// Whether the key is a TOML boolean (written as `true` / `false`, not
    /// as a string): the root `mouse`, the memory flags, `ai.context`,
    /// `ai.notify_sound`, `ai.usage.line`, `ai.usage.statusline`, `ai.tools.enabled`, the six family switches,
    /// `ai.servers.llamacpp.managed` and the orchestrator flags. Every other
    /// owned key holds a string; `ai.memory.port` is owned but never edited.
    pub fn is_flag(&self) -> bool {
        (self.table.is_empty() && self.key == "mouse")
            || (self.table == MEMORY_TABLE
                && matches!(
                    self.key,
                    "enabled" | "acknowledged" | "mirror_acknowledged" | "local"
                ))
            || (self.table == "ai" && matches!(self.key, "context" | "notify_sound" | "local_only"))
            || (self.table == TOOLS_TABLE
                && (self.key == "enabled" || ToolToggle::ALL.iter().any(|t| t.key() == self.key)))
            || (self.table == USAGE_TABLE && matches!(self.key, "line" | "statusline"))
            || (self.table == LLAMACPP_TABLE && self.key == "managed")
            || (self.table == ORCHESTRATOR_TABLE && matches!(self.key, "enabled" | "acknowledged"))
    }
}

/// The array of tables of the project entries; the table of a project edit.
pub const PROJECTS_TABLE: &str = "ai.projects";

/// The key of a project edit that turns an entry on.
pub const PROJECT_ON: &str = "local_only";

/// The key of a project edit that removes an entry.
pub const PROJECT_OFF: &str = "remove";

/// The dotted table of the llama-server lazarobox manages.
pub const LLAMACPP_TABLE: &str = "ai.servers.llamacpp";

/// The dotted table of the memory keys.
pub const MEMORY_TABLE: &str = "ai.memory";

/// The dotted table of the orchestrator keys.
pub const ORCHESTRATOR_TABLE: &str = "ai.orchestrator";

/// The dotted table of the usage display keys.
pub const USAGE_TABLE: &str = "ai.usage";

/// The dotted table of the billing mode of each CLI engine.
pub const BILLING_TABLE: &str = "ai.usage.billing";

/// The dotted table of the agent tools keys.
pub const TOOLS_TABLE: &str = "ai.tools";

/// Why a config file was rejected; the text is one short line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A readable file: the config, plus one line per key that was invalid and
/// fell back to its default.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Parsed {
    pub config: Config,
    pub ai: AiConfig,
    /// `[workspace] dir`: absolute, `~` already expanded; `None` when unset
    /// or invalid. Whether the folder exists is checked at startup.
    pub workspace_dir: Option<PathBuf>,
    pub problems: Vec<String>,
}

impl Config {
    /// Parses `config.toml`. Missing keys take their defaults. An unknown key
    /// inside a table lazarobox owns is ignored and noted as a problem (see
    /// [`note_unknown_keys`]); keys outside those tables are the user's own
    /// and are not checked.
    ///
    /// The result does not depend on the environment: the memory port default
    /// is 7437. See [`Config::parse_with_port_env`].
    pub fn parse(text: &str) -> Result<Parsed, ConfigError> {
        Self::parse_with_port_env(text, None)
    }

    /// Like [`Config::parse`], with the value of `ENGRAM_PORT` given: a valid
    /// one is the default memory port. Callers read the environment once.
    pub fn parse_with_port_env(text: &str, port_env: Option<&str>) -> Result<Parsed, ConfigError> {
        Self::parse_with_home(text, port_env, None)
    }

    /// Like [`Config::parse_with_port_env`], with `$HOME` given so that a
    /// `~` in `[workspace] dir` expands. Without it such a path is relative.
    pub fn parse_with_home(
        text: &str,
        port_env: Option<&str>,
        home: Option<&Path>,
    ) -> Result<Parsed, ConfigError> {
        let table: Table = text.parse().map_err(|error: toml::de::Error| {
            let message = error.message().lines().next().unwrap_or_default().trim();
            ConfigError(
                if message.is_empty() {
                    "invalid TOML"
                } else {
                    message
                }
                .to_owned(),
            )
        })?;
        let defaults = Config::default();
        let mut problems = Vec::new();
        let mut position = |section: &str, default: BarPosition| {
            read_position(&table, section, &mut problems).unwrap_or(default)
        };
        let statusline = position("statusline", defaults.bars.statusline);
        let tabbar = position("tabbar", defaults.bars.tabbar);
        let mouse = match table.get("mouse") {
            None => defaults.mouse,
            Some(Value::Boolean(on)) => *on,
            Some(_) => {
                problems.push("mouse: expected true or false".to_owned());
                defaults.mouse
            }
        };
        let update_check = read_section_bool(&table, "updates", "check", &mut problems)
            .unwrap_or(defaults.update_check);
        let star_notice = read_section_bool(&table, "notices", "star", &mut problems)
            .unwrap_or(defaults.star_notice);
        let blink =
            read_section_bool(&table, "notices", "blink", &mut problems).unwrap_or(defaults.blink);
        // A `notices` that is no table is one problem, not one for each key.
        problems.dedup();
        let build_jobs = read_build_jobs(&table, &mut problems).unwrap_or(defaults.build_jobs);
        let theme = colors::read_theme(&table, &mut problems);
        let ai = ai::config::read_with_port_env(&table, &mut problems, port_env);
        let workspace_dir = read_workspace(&table, &mut problems, home);
        // Last, so a wrong value stays the first problem of the notice.
        for (section, known) in OWNED_SECTIONS {
            if let Some(Value::Table(section_table)) = table.get(section) {
                note_unknown_keys(section_table, section, known, &mut problems);
            }
        }
        ai::config::note_unknown_ai_keys(&table, &mut problems);
        if table.contains_key("local_only") {
            problems.push("local_only: put it under [ai] (local only is off)".to_owned());
        }
        Ok(Parsed {
            config: Self {
                bars: BarPositions { statusline, tabbar },
                mouse,
                update_check,
                star_notice,
                blink,
                build_jobs,
                theme,
            },
            ai,
            workspace_dir,
            problems,
        })
    }

    /// The config for the result of reading the file, plus the startup
    /// notice when something needs the user's attention.
    pub fn load(read: io::Result<String>) -> (Self, Option<String>) {
        let (config, _, notice) = Self::load_with_ai(read, None);
        (config, notice)
    }

    /// Like [`Config::load`], and the saved AI choice too. `port_env` is the
    /// value of `ENGRAM_PORT`, read once by the caller at startup.
    pub fn load_with_ai(
        read: io::Result<String>,
        port_env: Option<&str>,
    ) -> (Self, AiConfig, Option<String>) {
        let (config, ai, notice, _) = Self::load_with_workspace(read, port_env, None);
        (config, ai, notice)
    }

    /// Like [`Config::load_with_ai`], and `[workspace] dir` too (`home` lets
    /// a `~` expand).
    pub fn load_with_workspace(
        read: io::Result<String>,
        port_env: Option<&str>,
        home: Option<&Path>,
    ) -> (Self, AiConfig, Option<String>, Option<PathBuf>) {
        let text = match read {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return (Self::default(), AiConfig::default(), None, None);
            }
            Err(error) => {
                let notice = Some(format!("config: {error}"));
                return (Self::default(), AiConfig::default(), notice, None);
            }
        };
        match Self::parse_with_home(&text, port_env, home) {
            Ok(Parsed {
                config,
                ai,
                workspace_dir,
                problems,
            }) if !problems.is_empty() => {
                let head = match problems.len() {
                    1 => "config".to_owned(),
                    n => format!("config ({n} problems)"),
                };
                let notice = Some(format!("{head}: {}", problems[0]));
                (config, ai, notice, workspace_dir)
            }
            Ok(Parsed {
                config,
                ai,
                workspace_dir,
                ..
            }) if ai.memory.enabled && !ai.memory.acknowledged => {
                let notice = Some(ai::config::UNACKNOWLEDGED_NOTICE.to_owned());
                (config, ai, notice, workspace_dir)
            }
            Ok(Parsed {
                config,
                ai,
                workspace_dir,
                ..
            }) => (config, ai, None, workspace_dir),
            Err(error) => {
                // Fail closed: a file that mentions `local_only` but cannot
                // be parsed must not open the cloud.
                if text.contains("local_only") {
                    let mut ai = AiConfig::default();
                    ai.set_local_only(true);
                    (
                        Self::default(),
                        ai,
                        Some(LOCAL_ONLY_UNREADABLE.to_owned()),
                        None,
                    )
                } else {
                    (
                        Self::default(),
                        AiConfig::default(),
                        Some(format!("config: {error}")),
                        None,
                    )
                }
            }
        }
    }
}

/// The startup notice when `config.toml` fails to parse and mentions
/// `local_only`: the mode stays on.
const LOCAL_ONLY_UNREADABLE: &str =
    "config: ai.local_only: config.toml could not be read (local only is on until this is fixed)";

/// The top-level tables lazarobox owns besides `[ai]` (see
/// [`ai::config::note_unknown_ai_keys`]), with the keys each one holds. The
/// root of the file is not checked: other top-level keys and tables are the
/// user's own.
const OWNED_SECTIONS: [(&str, &[&str]); 7] = [
    ("build", &["jobs"]),
    ("notices", &["blink", "star"]),
    ("statusline", &["position"]),
    ("tabbar", &["position"]),
    (THEME_TABLE, THEME_KEYS),
    ("updates", &["check"]),
    ("workspace", &["dir"]),
];

/// Notes `unknown key: <path>.<key>` for every key of the owned table at
/// `path` that is not in `known`. The value is ignored. A key that is not a
/// bare TOML key is shown quoted, with its control characters escaped, so the
/// notice stays one plain line.
pub(crate) fn note_unknown_keys(
    table: &Table,
    path: &str,
    known: &[&str],
    problems: &mut Vec<String>,
) {
    for key in table.keys().filter(|key| !known.contains(&key.as_str())) {
        let bare = !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if bare {
            problems.push(format!("unknown key: {path}.{key}"));
        } else {
            problems.push(format!("unknown key: {path}.{key:?}"));
        }
    }
}

/// `workspace.dir`, or `None` (with a problem noted) when it is invalid. An
/// empty string is unset. `~` expands against `home`.
fn read_workspace(
    table: &Table,
    problems: &mut Vec<String>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let section = match table.get("workspace")? {
        Value::Table(section) => section,
        _ => {
            problems.push("workspace: expected a table".to_owned());
            return None;
        }
    };
    let Value::String(raw) = section.get("dir")? else {
        problems.push("workspace.dir: expected a string".to_owned());
        return None;
    };
    let path = match (raw.as_str(), raw.strip_prefix("~/"), home) {
        ("", ..) => return None,
        ("~", _, Some(home)) => home.to_path_buf(),
        (_, Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(raw),
    };
    if !path.is_absolute() {
        problems.push("workspace.dir: expected an absolute path".to_owned());
        return None;
    }
    Some(path)
}

/// The table of `jobs`.
pub const BUILD_TABLE: &str = "build";

/// `build.jobs`: `"auto"` or a whole number from 1, or `None` (with a
/// problem noted) when it is missing or invalid.
fn read_build_jobs(table: &Table, problems: &mut Vec<String>) -> Option<BuildJobs> {
    let section = match table.get(BUILD_TABLE)? {
        Value::Table(section) => section,
        _ => {
            problems.push("build: expected a table".to_owned());
            return None;
        }
    };
    let jobs = match section.get("jobs")? {
        Value::String(text) if text == "auto" => Some(BuildJobs::Auto),
        Value::Integer(n) => u16::try_from(*n)
            .ok()
            .and_then(NonZeroU16::new)
            .map(BuildJobs::Fixed),
        _ => None,
    };
    if jobs.is_none() {
        problems.push(format!(
            "build.jobs: expected \"auto\" or a whole number from 1 to {}",
            u16::MAX
        ));
    }
    jobs
}

/// `section.key` as a boolean (`updates.check`, `notices.star`), or `None`
/// (with a problem noted) when it is missing or invalid, so the caller falls
/// back to the default.
fn read_section_bool(
    table: &Table,
    section: &str,
    key: &str,
    problems: &mut Vec<String>,
) -> Option<bool> {
    let section_table = match table.get(section)? {
        Value::Table(section_table) => section_table,
        _ => {
            problems.push(format!("{section}: expected a table"));
            return None;
        }
    };
    match section_table.get(key)? {
        Value::Boolean(on) => Some(*on),
        _ => {
            problems.push(format!("{section}.{key}: expected true or false"));
            None
        }
    }
}

/// `section.position`, or `None` (with a problem noted) when it is missing
/// or invalid, so the caller falls back to the default for that key only.
fn read_position(table: &Table, section: &str, problems: &mut Vec<String>) -> Option<BarPosition> {
    let section_table = match table.get(section) {
        None => return None,
        Some(Value::Table(section_table)) => section_table,
        Some(_) => {
            problems.push(format!("{section}: expected a table"));
            return None;
        }
    };
    match section_table.get("position")?.as_str() {
        Some("top") => Some(BarPosition::Top),
        Some("bottom") => Some(BarPosition::Bottom),
        _ => {
            problems.push(format!(
                "{section}.position: expected \"top\" or \"bottom\""
            ));
            None
        }
    }
}

/// `$XDG_CONFIG_HOME/lazarobox/config.toml`, else `$HOME/.config/...`. Per
/// the XDG spec, an empty or relative `XDG_CONFIG_HOME` or `HOME` is ignored.
pub fn config_path(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            let home = PathBuf::from(home?);
            home.is_absolute().then(|| home.join(".config"))
        })?;
    Some(base.join("lazarobox").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use BarPosition::{Bottom, Top};

    fn bars(statusline: BarPosition, tabbar: BarPosition) -> BarPositions {
        BarPositions { statusline, tabbar }
    }

    fn parse(text: &str) -> Config {
        Config::parse(text).unwrap().config
    }

    fn problems(text: &str) -> Vec<String> {
        Config::parse(text).unwrap().problems
    }

    // Spec: Defaults.
    #[test]
    fn defaults_are_statusline_bottom_tabbar_top_mouse_on() {
        let expected = Config {
            bars: bars(Bottom, Top),
            mouse: true,
            update_check: true,
            star_notice: true,
            blink: true,
            build_jobs: BuildJobs::Auto,
            theme: ThemeColors::default(),
        };
        assert_eq!(Config::default(), expected);
        assert_eq!(parse(""), expected);
        assert_eq!(parse("[statusline]\n[tabbar]\n"), expected);
    }

    // Spec: Each position value.
    #[test]
    fn each_position_is_read() {
        assert_eq!(
            parse("[statusline]\nposition = \"top\"").bars.statusline,
            Top
        );
        assert_eq!(
            parse("[statusline]\nposition = \"bottom\"").bars.statusline,
            Bottom
        );
        assert_eq!(parse("[tabbar]\nposition = \"top\"").bars.tabbar, Top);
        assert_eq!(parse("[tabbar]\nposition = \"bottom\"").bars.tabbar, Bottom);
    }

    #[test]
    fn a_partial_file_keeps_the_other_defaults() {
        let c = parse("[tabbar]\nposition = \"bottom\"");
        assert_eq!(c.bars, bars(Bottom, Bottom));
    }

    #[test]
    fn mouse_is_read_at_the_top_level() {
        assert!(parse("mouse = true").mouse);
        assert!(!parse("mouse = false").mouse);
    }

    // Spec: Invalid values fall back per key.
    #[test]
    fn only_unparseable_toml_is_an_error() {
        for text in ["[statusline]\nposition = ", "not toml at all", "[tabbar"] {
            let e = Config::parse(text).unwrap_err().to_string();
            assert!(!e.is_empty() && !e.contains('\n'), "{text:?}: {e:?}");
        }
    }

    #[test]
    fn an_invalid_value_falls_back_for_that_key_only() {
        let text =
            "mouse = true\n[statusline]\nposition = \"middle\"\n[tabbar]\nposition = \"bottom\"";
        let parsed = Config::parse(text).unwrap();
        // The bad key is the default; every other key survives.
        assert_eq!(parsed.config.bars, bars(Bottom, Bottom));
        assert!(parsed.config.mouse);
        assert_eq!(
            parsed.problems,
            [r#"statusline.position: expected "top" or "bottom""#]
        );
    }

    #[test]
    fn each_invalid_key_and_type_is_reported_with_its_key() {
        for (text, expected) in [
            (
                "[statusline]\nposition = \"middle\"",
                r#"statusline.position: expected "top" or "bottom""#,
            ),
            (
                "[tabbar]\nposition = \"TOP\"",
                r#"tabbar.position: expected "top" or "bottom""#,
            ),
            (
                "[tabbar]\nposition = 3",
                r#"tabbar.position: expected "top" or "bottom""#,
            ),
            ("mouse = \"yes\"", "mouse: expected true or false"),
            ("statusline = 3", "statusline: expected a table"),
        ] {
            assert_eq!(problems(text), [expected], "{text:?}");
            assert_eq!(parse(text), Config::default(), "{text:?}");
        }
    }

    #[test]
    fn a_bad_mouse_keeps_the_valid_positions() {
        let c = parse("mouse = 1\n[statusline]\nposition = \"top\"");
        assert_eq!(c.bars.statusline, Top);
        // A bad value falls back to the default, which is on.
        assert!(c.mouse);
    }

    #[test]
    fn valid_files_have_no_problems() {
        assert!(problems("[statusline]\nposition = \"top\"").is_empty());
    }

    // Spec (config-unknown-keys): unknown keys are ignored; only the one in
    // an owned table is reported.
    #[test]
    fn unknown_keys_and_tables_are_ignored() {
        let text = "custom = \"x\"\n[statusline]\nposition = \"top\"\ncolor = 1\n[other]\na = 1";
        assert_eq!(parse(text).bars.statusline, Top);
        assert_eq!(problems(text), ["unknown key: statusline.color"]);
    }

    // Spec (#544): `[theme]` colors, by role.
    #[test]
    fn theme_colors_are_read_and_a_missing_key_keeps_its_default() {
        use colors::{Rgb, Role};
        let text = "[theme]\nprimary = \"#112233\"\nerror = \"#aAbBcC\"";
        let theme = parse(text).theme;
        assert_eq!(theme.get(Role::Primary), Some(Rgb(0x11, 0x22, 0x33)));
        assert_eq!(theme.get(Role::Error), Some(Rgb(0xAA, 0xBB, 0xCC)));
        for role in Role::ALL {
            if !matches!(role, Role::Primary | Role::Error) {
                assert_eq!(theme.get(role), None, "{role:?}");
            }
        }
        assert!(problems(text).is_empty());
        assert_eq!(Config::load(Ok(text.into())).1, None);
    }

    #[test]
    fn every_theme_key_is_read() {
        use colors::{Rgb, Role};
        for role in Role::ALL {
            let text = format!("[theme]\n{} = \"#010203\"", role.key());
            assert_eq!(parse(&text).theme.get(role), Some(Rgb(1, 2, 3)), "{role:?}");
            assert!(problems(&text).is_empty(), "{role:?}");
        }
    }

    #[test]
    fn a_bad_theme_color_keeps_its_default_and_the_notice_names_it() {
        use colors::{Rgb, Role};
        let text = "[theme]\nprimary = \"cyan\"\nerror = \"#F38BA8\"\nai = 3";
        let (config, notice) = Config::load(Ok(text.into()));
        assert_eq!(config.theme.get(Role::Primary), None);
        assert_eq!(config.theme.get(Role::Ai), None);
        assert_eq!(config.theme.get(Role::Error), Some(Rgb(0xF3, 0x8B, 0xA8)));
        assert_eq!(
            notice.as_deref(),
            Some(r##"config (2 problems): theme.primary: expected a color like "#00E5FF""##)
        );
        assert_eq!(
            problems(text),
            [
                r##"theme.primary: expected a color like "#00E5FF""##,
                r##"theme.ai: expected a color like "#00E5FF""##,
            ]
        );
    }

    #[test]
    fn a_theme_that_is_not_a_table_gives_one_notice_and_the_defaults() {
        let text = "theme = \"dark\"";
        let (config, notice) = Config::load(Ok(text.into()));
        assert_eq!(config, Config::default());
        assert_eq!(notice.as_deref(), Some("config: theme: expected a table"));
    }

    // Spec: Missing file, unreadable file, invalid file, mouse notice.
    #[test]
    fn a_missing_file_is_silent_defaults() {
        let err = io::Error::from(ErrorKind::NotFound);
        assert_eq!(Config::load(Err(err)), (Config::default(), None));
    }

    #[test]
    fn an_unreadable_file_gives_defaults_and_a_notice() {
        let err = io::Error::from(ErrorKind::PermissionDenied);
        let (config, notice) = Config::load(Err(err));
        assert_eq!(config, Config::default());
        let notice = notice.unwrap();
        assert!(notice.starts_with("config: "), "{notice}");
        assert!(!notice.contains('\n'));
    }

    #[test]
    fn unparseable_toml_gives_all_defaults_and_a_notice() {
        let (config, notice) = Config::load(Ok("mouse = false\n[tabbar\n".into()));
        assert_eq!(config, Config::default());
        let notice = notice.unwrap();
        assert!(notice.starts_with("config: "), "{notice}");
        assert!(!notice.contains('\n'), "{notice}");
    }

    #[test]
    fn an_invalid_key_keeps_the_rest_and_the_notice_names_it() {
        let text = "[statusline]\nposition = \"top\"\n[tabbar]\nposition = \"left\"";
        let (config, notice) = Config::load(Ok(text.into()));
        assert_eq!(config.bars, bars(Top, Top));
        assert_eq!(
            notice.as_deref(),
            Some(r#"config: tabbar.position: expected "top" or "bottom""#)
        );
    }

    #[test]
    fn several_invalid_keys_report_the_count_then_the_first() {
        let text = "mouse = 3\n[statusline]\nposition = \"x\"\n[tabbar]\nposition = \"y\"";
        let (config, notice) = Config::load(Ok(text.into()));
        assert_eq!(config, Config::default());
        assert_eq!(
            notice.as_deref(),
            Some(r#"config (3 problems): statusline.position: expected "top" or "bottom""#)
        );
    }

    #[test]
    fn a_problem_notice_is_the_only_notice_with_mouse_on() {
        let (config, notice) = Config::load(Ok("mouse = true\n[tabbar]\nposition = 1".into()));
        assert!(config.mouse);
        assert!(notice.unwrap().contains("tabbar.position"));
    }

    #[test]
    fn a_valid_file_loads_without_a_notice() {
        let (config, notice) = Config::load(Ok("[statusline]\nposition = \"top\"".into()));
        assert_eq!(config.bars.statusline, Top);
        assert_eq!(notice, None);
    }

    // Spec: mouse is supported, so neither value gives a notice.
    #[test]
    fn mouse_true_is_accepted_without_a_notice() {
        let text = "mouse = true\n[tabbar]\nposition = \"bottom\"";
        let (config, notice) = Config::load(Ok(text.into()));
        assert!(config.mouse);
        assert_eq!(config.bars.tabbar, Bottom);
        assert_eq!(notice, None);
    }

    #[test]
    fn mouse_false_is_accepted_without_a_notice() {
        let (config, notice) = Config::load(Ok("mouse = false\n".into()));
        assert!(!config.mouse);
        assert_eq!(notice, None);
    }

    #[test]
    fn an_empty_file_turns_the_mouse_on_without_a_notice() {
        let (config, notice) = Config::load(Ok(String::new()));
        assert!(config.mouse);
        assert_eq!(notice, None);
    }

    #[test]
    fn a_bad_mouse_falls_back_to_on_and_names_the_key() {
        let (config, notice) = Config::load(Ok("mouse = \"yes\"\n".into()));
        assert!(config.mouse);
        assert_eq!(
            notice.as_deref(),
            Some("config: mouse: expected true or false")
        );
    }

    #[test]
    fn the_update_check_is_on_by_default() {
        assert!(parse("").update_check);
        assert!(parse("[updates]\n").update_check);
    }

    #[test]
    fn the_update_check_can_be_turned_off() {
        assert!(!parse("[updates]\ncheck = false").update_check);
        assert!(parse("[updates]\ncheck = true").update_check);
    }

    #[test]
    fn a_bad_update_check_falls_back_to_on_with_the_usual_notice() {
        let (config, notice) = Config::load(Ok("[updates]\ncheck = \"no\"\n".into()));
        assert!(config.update_check);
        assert_eq!(
            notice.as_deref(),
            Some("config: updates.check: expected true or false")
        );
        let (config, notice) = Config::load(Ok("updates = 1\n".into()));
        assert!(config.update_check);
        assert_eq!(notice.as_deref(), Some("config: updates: expected a table"));
    }

    #[test]
    fn the_star_notice_is_on_by_default_and_can_be_turned_off() {
        assert!(parse("").star_notice);
        assert!(parse("[notices]\n").star_notice);
        assert!(parse("[notices]\nstar = true").star_notice);
        assert!(!parse("[notices]\nstar = false").star_notice);
    }

    #[test]
    fn the_board_blinks_by_default_and_can_be_kept_still() {
        for on in ["", "[notices]\n", "[notices]\nblink = true"] {
            assert!(parse(on).blink, "{on:?}");
        }
        assert!(!parse("[notices]\nblink = false").blink);
        assert!(problems("[notices]\nblink = false").is_empty());
        let (config, notice) = Config::load(Ok("[notices]\nblink = 0\n".into()));
        assert!(config.blink);
        assert_eq!(
            notice.as_deref(),
            Some("config: notices.blink: expected true or false")
        );
    }

    #[test]
    fn a_bad_star_notice_falls_back_to_on_with_the_usual_notice() {
        let (config, notice) = Config::load(Ok("[notices]\nstar = \"no\"\n".into()));
        assert!(config.star_notice);
        assert_eq!(
            notice.as_deref(),
            Some("config: notices.star: expected true or false")
        );
        let (config, notice) = Config::load(Ok("notices = 1\n".into()));
        assert!(config.star_notice);
        assert_eq!(notice.as_deref(), Some("config: notices: expected a table"));
        assert_eq!(
            problems("[notices]\nstars = false"),
            ["unknown key: notices.stars"]
        );
    }

    #[test]
    fn a_bad_update_check_keeps_the_other_keys() {
        let c = parse("mouse = false\n[updates]\ncheck = 3");
        assert!(!c.mouse);
    }

    fn jobs(n: u16) -> BuildJobs {
        BuildJobs::Fixed(NonZeroU16::new(n).unwrap())
    }

    #[test]
    fn build_jobs_are_auto_by_default() {
        assert_eq!(parse("").build_jobs, BuildJobs::Auto);
        assert_eq!(parse("[build]\n").build_jobs, BuildJobs::Auto);
        assert_eq!(
            parse("[build]\njobs = \"auto\"").build_jobs,
            BuildJobs::Auto
        );
    }

    #[test]
    fn build_jobs_read_a_whole_number() {
        assert_eq!(parse("[build]\njobs = 1").build_jobs, jobs(1));
        assert_eq!(parse("[build]\njobs = 24").build_jobs, jobs(24));
    }

    #[test]
    fn bad_build_jobs_fall_back_to_auto_with_a_notice() {
        let expected = "config: build.jobs: expected \"auto\" or a whole number from 1 to 65535";
        for text in [
            "jobs = 0",
            "jobs = -2",
            "jobs = 70000",
            "jobs = \"max\"",
            "jobs = 2.5",
        ] {
            let (config, notice) = Config::load(Ok(format!("[build]\n{text}\n")));
            assert_eq!(config.build_jobs, BuildJobs::Auto, "{text}");
            assert_eq!(notice.as_deref(), Some(expected), "{text}");
        }
        let (config, notice) = Config::load(Ok("build = 4\nmouse = false\n".into()));
        assert_eq!(config.build_jobs, BuildJobs::Auto);
        assert!(!config.mouse);
        assert_eq!(notice.as_deref(), Some("config: build: expected a table"));
    }

    #[test]
    fn an_unknown_build_key_is_noted() {
        assert_eq!(problems("[build]\njob = 4"), ["unknown key: build.job"]);
    }

    #[test]
    fn build_jobs_save_as_a_number_and_auto_as_a_string() {
        let edit = |value: &'static str| ConfigEdit {
            table: BUILD_TABLE,
            key: "jobs",
            value: value.into(),
        };
        assert!(edit("6").is_integer());
        assert!(edit("auto").is_integer());
        assert!(!edit("6").is_flag());
    }

    fn ai(engine: Option<&str>, model: Option<&str>) -> AiConfig {
        AiConfig::general(engine, model)
    }

    // Spec: Defaults (AI unset).
    #[test]
    fn an_empty_file_has_unset_ai() {
        assert_eq!(Config::parse("").unwrap().ai, AiConfig::default());
        let (config, loaded, notice) = Config::load_with_ai(Ok(String::new()), None);
        assert_eq!(
            (config, loaded, notice),
            (Config::default(), ai(None, None), None)
        );
    }

    // Spec: AI keys parsed.
    #[test]
    fn load_with_ai_returns_the_saved_choice_without_a_notice() {
        let text =
            "[ai]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n[tabbar]\nposition = \"bottom\"";
        let (config, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(config.bars.tabbar, Bottom);
        assert_eq!(loaded, ai(Some("ollama"), Some("llama3:8b")));
        assert_eq!(notice, None);
    }

    // Spec: Invalid AI types fall back per key.
    #[test]
    fn a_bad_ai_key_keeps_the_rest_and_the_notice_names_it() {
        let text = "[ai]\nengine = 3\n[tabbar]\nposition = \"bottom\"";
        let (config, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(config.bars.tabbar, Bottom);
        assert_eq!(loaded, ai(None, None));
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.engine: expected a string")
        );
    }

    // Spec: Non-table ai.
    #[test]
    fn a_non_table_ai_gives_one_notice() {
        let (_, loaded, notice) = Config::load_with_ai(Ok("ai = 3".into()), None);
        assert_eq!(loaded, ai(None, None));
        assert_eq!(notice.as_deref(), Some("config: ai: expected a table"));
    }

    #[test]
    fn a_valid_ai_table_survives_another_invalid_key() {
        let text = "mouse = 3\n[ai]\nengine = \"ollama\"\nmodel = \"llama3:8b\"";
        let (config, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(config.mouse, Config::default().mouse);
        assert_eq!(loaded, ai(Some("ollama"), Some("llama3:8b")));
        assert_eq!(
            notice.as_deref(),
            Some("config: mouse: expected true or false")
        );
    }

    #[test]
    fn task_problems_count_after_the_general_ones() {
        let text = "[ai.tasks.code]\nengine = 5\n[ai.tasks.chat]\nmodel = 6\n";
        let (_, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(loaded, ai(None, None));
        assert_eq!(
            notice.as_deref(),
            Some("config (2 problems): ai.tasks.code.engine: expected a string")
        );
    }

    // Spec: Non-table ai.tasks.
    #[test]
    fn a_non_table_tasks_key_gives_one_notice_and_keeps_general() {
        let (_, loaded, notice) =
            Config::load_with_ai(Ok("[ai]\nengine = \"claude\"\ntasks = 3".into()), None);
        assert_eq!(loaded, ai(Some("claude"), None));
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.tasks: expected a table")
        );
    }

    #[test]
    fn ai_problems_count_with_the_others() {
        let text = "mouse = 3\n[ai]\nengine = 1\nmodel = 2";
        let (_, _, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(
            notice.as_deref(),
            Some("config (3 problems): mouse: expected true or false")
        );
    }

    // Spec (configuration): Unknown profile value; Non-string profile; the
    // other keys of the file are respected.
    #[test]
    fn a_bad_profile_gives_one_notice_and_keeps_the_rest() {
        use crate::core::ai::config::Profile;
        let text =
            "[ai]\nprofile = \"wizard\"\nengine = \"ollama\"\n[tabbar]\nposition = \"bottom\"";
        let (config, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(config.bars.tabbar, Bottom);
        assert_eq!(loaded.profile(), Profile::Programmer);
        assert_eq!(
            loaded
                .get(crate::core::ai::config::Task::General)
                .engine
                .as_deref(),
            Some("ollama")
        );
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.profile: expected \"analyst\" or \"programmer\"")
        );
        let (_, _, notice) = Config::load_with_ai(Ok("[ai]\nprofile = 3".into()), None);
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.profile: expected a string")
        );
    }

    // Spec (configuration): a valid profile never raises a notice.
    #[test]
    fn a_valid_profile_raises_no_notice() {
        use crate::core::ai::config::Profile;
        for (value, want) in [
            ("analyst", Profile::Analyst),
            ("programmer", Profile::Programmer),
            ("", Profile::Programmer),
        ] {
            let (_, loaded, notice) =
                Config::load_with_ai(Ok(format!("[ai]\nprofile = \"{value}\"")), None);
            assert_eq!((loaded.profile(), notice), (want, None), "{value:?}");
        }
    }

    // Spec (configuration): the profile counts with the other problems.
    #[test]
    fn a_profile_problem_counts_with_the_others() {
        let text = "[statusline]\nposition = \"middle\"\n[ai]\nprofile = 3";
        let (_, _, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(
            notice.as_deref(),
            Some("config (2 problems): statusline.position: expected \"top\" or \"bottom\"")
        );
        let (_, loaded, notice) = Config::load_with_ai(Ok("ai = 3\n".into()), None);
        assert_eq!(
            loaded.profile(),
            crate::core::ai::config::Profile::Programmer
        );
        assert_eq!(notice.as_deref(), Some("config: ai: expected a table"));
    }

    // Spec: File location.
    #[test]
    fn the_path_prefers_xdg_then_home() {
        let p =
            |x: Option<&str>, h: Option<&str>| config_path(x.map(Into::into), h.map(Into::into));
        let xdg = Some("/x/lazarobox/config.toml".into());
        let home = Some("/h/.config/lazarobox/config.toml".into());
        assert_eq!(p(Some("/x"), Some("/h")), xdg);
        assert_eq!(p(None, Some("/h")), home);
        assert_eq!(p(Some(""), Some("/h")), home);
        assert_eq!(p(Some("rel"), Some("/h")), home);
        assert_eq!(p(None, None), None);
        // Spec: Relative or empty HOME is ignored.
        assert_eq!(p(None, Some("")), None);
        assert_eq!(p(None, Some("rel")), None);
        assert_eq!(p(Some("/x"), Some("")), xdg);
    }

    // Spec (chat-memory): enabled without the acknowledgement.
    #[test]
    fn enabled_memory_without_the_acknowledgement_gives_the_privacy_notice() {
        let (_, loaded, notice) =
            Config::load_with_ai(Ok("[ai.memory]\nenabled = true\n".into()), None);
        assert!(loaded.memory.enabled && !loaded.memory.active());
        assert_eq!(
            notice.as_deref(),
            Some("memory: turn it on from the menu to review the privacy note")
        );
    }

    #[test]
    fn an_acknowledged_or_disabled_memory_gives_no_notice() {
        for text in [
            "[ai.memory]\nenabled = true\nacknowledged = true\n",
            "[ai.memory]\nacknowledged = true\n",
            "[ai.memory]\nenabled = false\n",
            "",
        ] {
            assert_eq!(
                Config::load_with_ai(Ok(text.into()), None).2,
                None,
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_privacy_notice_is_shown_with_mouse_on() {
        let text = "mouse = true\n[ai.memory]\nenabled = true\n";
        let (config, _, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert!(config.mouse);
        assert_eq!(notice.as_deref(), Some(ai::config::UNACKNOWLEDGED_NOTICE));
    }

    // The root `mouse` key is a boolean, written as `true` / `false`.
    #[test]
    fn the_root_mouse_edit_is_a_flag() {
        let edit = |table, key| ConfigEdit {
            table,
            key,
            value: Cow::Borrowed("false"),
        };
        assert!(edit("", "mouse").is_flag());
        assert!(!edit("", "other").is_flag());
        assert!(!edit("tabbar", "mouse").is_flag());
    }

    // The environment is a parameter, never read here.
    #[test]
    fn load_with_ai_takes_the_port_default_from_its_argument() {
        let port = |env| Config::load_with_ai(Ok(String::new()), env).1.memory.port;
        assert_eq!(port(None), 7437);
        assert_eq!(port(Some("8123")), 8123);
        assert_eq!(port(Some(" 8123\n")), 8123);
        assert_eq!(port(Some("abc")), 7437);
    }

    // Spec: Counted with other problems.
    #[test]
    fn a_memory_problem_is_counted_like_any_other() {
        let text = "[ai.memory]\nport = 0\n[statusline]\nposition = \"middle\"\n";
        let (config, loaded, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(config, Config::default());
        assert_eq!(loaded.memory.port, 7437);
        assert!(
            notice.unwrap().starts_with("config (2 problems): "),
            "counted"
        );
    }

    // Spec: Non-table ai.memory.
    #[test]
    fn a_non_table_memory_gives_one_config_notice() {
        let (_, loaded, notice) = Config::load_with_ai(Ok("[ai]\nmemory = 3\n".into()), None);
        assert_eq!(loaded.memory, Default::default());
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.memory: expected a table")
        );
    }

    fn workspace(text: &str, home: Option<&str>) -> (Option<std::path::PathBuf>, Vec<String>) {
        let parsed = Config::parse_with_home(text, None, home.map(std::path::Path::new)).unwrap();
        (parsed.workspace_dir, parsed.problems)
    }

    // Spec (configuration): Workspace key.
    #[test]
    fn workspace_dir_defaults_to_unset() {
        assert_eq!(workspace("", None), (None, vec![]));
        assert_eq!(workspace("[workspace]\n", None), (None, vec![]));
        assert_eq!(workspace("[workspace]\ndir = \"\"", None), (None, vec![]));
    }

    #[test]
    fn workspace_dir_takes_absolute_and_tilde() {
        let abs = workspace("[workspace]\ndir = \"/w/proj\"", Some("/h"));
        assert_eq!(abs, (Some("/w/proj".into()), vec![]));
        let tilde = workspace("[workspace]\ndir = \"~/code\"", Some("/h"));
        assert_eq!(tilde, (Some("/h/code".into()), vec![]));
        let alone = workspace("[workspace]\ndir = \"~\"", Some("/h"));
        assert_eq!(alone, (Some("/h".into()), vec![]));
    }

    #[test]
    fn workspace_dir_rejects_relative_and_wrong_types_for_that_key_only() {
        let relative = workspace("[workspace]\ndir = \"proj\"", Some("/h"));
        assert_eq!(
            relative,
            (
                None,
                vec!["workspace.dir: expected an absolute path".into()]
            )
        );
        let no_home = workspace("[workspace]\ndir = \"~/x\"", None);
        assert_eq!(no_home.0, None);
        let number = workspace("[workspace]\ndir = 3", None);
        assert_eq!(
            number,
            (None, vec!["workspace.dir: expected a string".into()])
        );
        let table = workspace("workspace = 3", None);
        assert_eq!(table, (None, vec!["workspace: expected a table".into()]));
    }

    #[test]
    fn workspace_ignores_unknown_keys_and_counts_problems() {
        // Spec (config-unknown-keys): the unknown key is reported, `dir` applies.
        let ok = workspace("[workspace]\ncolour = \"red\"\ndir = \"/w\"", None);
        assert_eq!(
            ok,
            (
                Some("/w".into()),
                vec!["unknown key: workspace.colour".to_owned()]
            )
        );
        let (_, _, notice, _) = Config::load_with_workspace(
            Ok("[workspace]\ncolour = \"red\"\ndir = \"/w\"".into()),
            None,
            None,
        );
        assert_eq!(
            notice.as_deref(),
            Some("config: unknown key: workspace.colour")
        );
        let (_, _, notice, dir) = Config::load_with_workspace(
            Ok("[workspace]\ndir = 3\n[statusline]\nposition = \"middle\"".into()),
            None,
            None,
        );
        assert_eq!(dir, None);
        assert!(notice.unwrap().starts_with("config (2 problems): "));
    }
    // Fail closed: a file that does not parse but mentions `local_only`
    // keeps the mode on, and the notice says so.
    #[test]
    fn a_file_that_fails_to_parse_and_mentions_local_only_keeps_it_on() {
        let notice_head = "config: ai.local_only: config.toml could not be read (local only is on until this is fixed)";
        let (_, ai, notice, _) =
            Config::load_with_workspace(Ok("[ai]\nlocal_only = tru\n".into()), None, None);
        assert!(ai.local_only());
        assert_eq!(notice.as_deref(), Some(notice_head));
        let (_, ai, notice, _) =
            Config::load_with_workspace(Ok("[ai\n# local_only = true\n".into()), None, None);
        assert!(ai.local_only());
        assert_eq!(notice.as_deref(), Some(notice_head));
        // Without the word the fallback is the plain defaults.
        let (_, ai, notice, _) = Config::load_with_workspace(Ok("[ai\n".into()), None, None);
        assert!(!ai.local_only());
        assert!(notice.unwrap().starts_with("config: "));
    }

    #[test]
    fn a_root_local_only_key_is_a_problem_and_leaves_the_mode_off() {
        let (_, ai, notice, _) =
            Config::load_with_workspace(Ok("local_only = true\n".into()), None, None);
        assert!(!ai.local_only());
        assert_eq!(
            notice.as_deref(),
            Some("config: local_only: put it under [ai] (local only is off)")
        );
    }

    // A bad Ollama cap reaches the startup notice, whole, and the keep-alive
    // next to it is still respected.
    #[test]
    fn a_bad_ollama_option_reaches_the_startup_notice() {
        let text = "[ai.servers.ollama]\nnum_ctx_cap = \"big\"\nkeep_alive = \"5m\"\n";
        let (_, ai, notice) = Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(
            notice.as_deref(),
            Some(
                "config: ai.servers.ollama.num_ctx_cap: expected a whole number of tokens from 1024 to 1048576"
            )
        );
        assert_eq!(ai.ollama_options().num_ctx_cap, 16_384);
        assert_eq!(
            ai.cache_options().keep_alive,
            Some(crate::core::ai::KeepAlive::from("5m"))
        );
    }

    // Spec (config-unknown-keys): an unknown key inside a table lazarobox
    // owns is reported by its full path; the file still loads and the key is
    // ignored.
    #[test]
    fn an_unknown_key_in_an_owned_table_is_reported_by_its_path() {
        // (the known part, the unknown line, the reported path)
        let cases = [
            ("[ai]", "tols = 1", "ai.tols"),
            ("", "[ai.tool]\nenabled = false", "ai.tool"),
            ("[statusline]", "postion = \"top\"", "statusline.postion"),
            ("[tabbar]", "side = \"top\"", "tabbar.side"),
            ("[theme]", "primry = \"#00E5FF\"", "theme.primry"),
            ("[updates]", "chek = false", "updates.chek"),
            ("[workspace]", "colour = \"red\"", "workspace.colour"),
            ("", "[ai.tasks.cod]\nengine = \"x\"", "ai.tasks.cod"),
            ("", "[ai.tasks.general]\nengine = \"x\"", "ai.tasks.general"),
            ("[ai.tasks.code]", "modle = \"x\"", "ai.tasks.code.modle"),
            ("[ai.usage]", "limit = 3", "ai.usage.limit"),
            (
                "[ai.usage.billing]",
                "openai = \"per-token\"",
                "ai.usage.billing.openai",
            ),
            ("[ai.tools]", "mode = \"fast\"", "ai.tools.mode"),
            ("[ai.chat]", "compact = \"off\"", "ai.chat.compact"),
            ("[ai.mcp]", "proxy = \"x\"", "ai.mcp.proxy"),
            (
                "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"a\"",
                "timeout = 5",
                "ai.mcp.servers[0].timeout",
            ),
            ("", "[ai.servers.llama]\nport = 1", "ai.servers.llama"),
            (
                "[ai.servers.ollama]",
                "managed = true",
                "ai.servers.ollama.managed",
            ),
            (
                "[ai.servers.llamacpp]",
                "modle = \"/m/q.gguf\"",
                "ai.servers.llamacpp.modle",
            ),
            (
                "[ai.memory]",
                "endpoint = \"http://x\"",
                "ai.memory.endpoint",
            ),
            (
                "[ai.orchestrator]",
                "notice_accepted = true",
                "ai.orchestrator.notice_accepted",
            ),
        ];
        for (known, unknown, path) in cases {
            let text = format!("{known}\n{unknown}\n");
            let without = Config::parse(known).unwrap();
            let parsed = Config::parse(&text).unwrap();
            let expected = format!("unknown key: {path}");
            assert_eq!(parsed.problems, std::slice::from_ref(&expected), "{text:?}");
            assert_eq!(parsed.config, without.config, "{text:?}");
            assert_eq!(parsed.ai, without.ai, "{text:?}");
            let (config, notice) = Config::load(Ok(text.clone()));
            assert_eq!(config, without.config, "{text:?}");
            assert_eq!(notice, Some(format!("config: {expected}")), "{text:?}");
        }
    }

    // Spec (config-unknown-keys): the known keys next to an unknown one
    // still apply, and the unknown key comes after the other problems.
    #[test]
    fn the_known_keys_apply_and_the_unknown_key_is_reported_last() {
        let text = "[ai]\ntols = 1\nengine = 3\nmodel = \"m\"\n[statusline]\nposition = \"top\"";
        let parsed = Config::parse(text).unwrap();
        assert_eq!(
            parsed.problems,
            ["ai.engine: expected a string", "unknown key: ai.tols"]
        );
        assert_eq!(parsed.config.bars.statusline, Top);
        assert_eq!(parsed.ai.get(Task::General).model.as_deref(), Some("m"));
        let (_, notice) = Config::load(Ok(text.into()));
        assert_eq!(
            notice.as_deref(),
            Some("config (2 problems): ai.engine: expected a string")
        );
    }

    // Spec (config-unknown-keys): a key that is not a bare TOML key is
    // shown quoted, its control characters escaped.
    #[test]
    fn an_unknown_key_that_needs_quotes_is_shown_quoted() {
        let text = "[ai]\n\"a.b\" = 1\n\"x\\u001b[2J\" = 2\n";
        assert_eq!(
            problems(text),
            ["unknown key: ai.\"a.b\"", "unknown key: ai.\"x\\u{1b}[2J\"",]
        );
    }

    // Spec (config-unknown-keys): keys and tables outside the owned tables
    // (the root of the file and tables lazarobox does not read) are the
    // user's own and are not reported.
    #[test]
    fn keys_outside_the_owned_tables_are_not_reported() {
        let text = "mine = \"x\"\n[custom]\nother = 1\n[custom.deep]\ny = 2\n[[plugins]]\nz = 3\n";
        assert_eq!(problems(text), Vec::<String>::new());
    }

    // Spec (config-unknown-keys): every key lazarobox reads, the root
    // `mouse` and llamacpp's `model` included, loads without a problem.
    #[test]
    fn every_known_key_loads_without_a_problem() {
        let text = r##"
mouse = false

[statusline]
position = "top"

[tabbar]
position = "bottom"

[theme]
background = "#181E24"
panel = "#202831"
primary = "#00E5FF"
info = "#89B4FA"
ai = "#CBA6F7"
success = "#A6E3A1"
warning = "#FAB387"
error = "#F38BA8"
muted = "#6C7086"
neutral = "#CDD6F4"

[updates]
check = false

[workspace]
dir = "/w"

[ai]
engine = "ollama"
model = "llama3:8b"
profile = "analyst"
context = false
notify = "bell"
notify_sound = false
tool_mark = "text"

[ai.tasks.code]
engine = "claude"
model = "opus"

[ai.tasks.chat]
engine = "llamacpp"
model = "m"

[ai.tasks.review]
engine = "codex"
model = "o"

[ai.tasks.summarize]
engine = "ollama"
model = "s"

[ai.tasks.orchestrate]
engine = "claude"
model = "opus"

[ai.usage]
line = false
statusline = false
turn_tokens = 1000
day_tokens = 100000
day_usd = 2.5

[ai.usage.billing]
claude = "per-token"
codex = "subscription"
gemini = "per-token"

[ai.tools]
enabled = true
approval = "run"
search = true
write = true
exec = true
git = true
git_write = true
github = true

[ai.chat]
compaction = "off"

[[ai.mcp.servers]]
name = "fs"
command = "mcp-fs"
args = ["--x"]
env = ["HOME"]
enabled = false
project = "/p"

[ai.servers.ollama]
port = 11500
keep_alive = "30m"
num_ctx_cap = 8192

[ai.servers.lmstudio]
port = 1235

[ai.servers.llamacpp]
port = 39080
managed = true
model = "/m/q.gguf"
args = ["-ngl", "99"]
idle_minutes = 5
cache_prompt = true

[ai.servers.vllm]
port = 8001

[ai.memory]
enabled = true
acknowledged = true
save_summaries = true
port = 7438

[ai.orchestrator]
enabled = true
acknowledged = true
worker_timeout_secs = 600
max_parallel = 2
max_workers = 8
run_timeout_mins = 30
max_turns = 6
"##;
        let parsed = Config::parse(text).unwrap();
        assert_eq!(parsed.problems, Vec::<String>::new());
        assert!(!parsed.config.mouse);
        assert_eq!(
            parsed.ai.managed().map(|server| server.model.clone()),
            Some(PathBuf::from("/m/q.gguf"))
        );
    }
}

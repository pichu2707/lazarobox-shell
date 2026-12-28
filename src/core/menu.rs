//! Config menu: a static descriptor table plus the pure state machine that
//! drives it. The popup only renders `MenuState::rows`, so a new setting is a
//! table entry and never a widget change.

use std::borrow::Cow;

mod account;
mod connectors;
pub mod feedback;
mod limit;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use self::limit::{HINT_LIMIT, NOTICE_LIMIT_ENTER, limit_text};

use super::{
    ai::{
        Detection, REFUSED,
        chat::usage_view::Billing,
        config::{AiConfig, ApprovalMode, NotifyMode, Profile, Task, ToolToggle, cycled_idle},
        hf::{AccountAsk, AccountReply, Answer, Ask, Job, TokenFacts},
        marks::ToolMark,
        mcp_catalog::{checks::Probed, presence::Presence},
        mcp_secrets::{CLIENT_FILE, Refusal, SecretText},
        menu::{AiMenu, ProjectFacts},
        ollama_lib::{self, Pull},
        picker::{
            BUSY, DeleteAsk, HINT_ASKING, HINT_CANCEL, InstallAsk, InstallReply, Level, Mark,
            NOT_IN_LIST, OllamaScreen, Outcome, PickKey, PickRow, Picker, QUERY_HINT, Running,
            Screen, Target,
        },
    },
    build_jobs,
    config::{
        BILLING_TABLE, BUILD_TABLE, BarPosition, Config, ConfigEdit, LLAMACPP_TABLE, MEMORY_TABLE,
        ORCHESTRATOR_TABLE, TOOLS_TABLE, USAGE_TABLE,
    },
    layout::Rect,
};

/// A setting that cycles through an ordered list of values. The value string
/// is both the display text and the TOML value.
pub struct Choice<T = Config> {
    pub table: &'static str,
    pub key: &'static str,
    pub values: &'static [&'static str],
    pub get: fn(&T) -> usize,
    pub set: fn(&mut T, usize),
}

/// What a draft row edits.
pub enum DraftValue {
    /// An `off`/`on` flag of the AI draft, written as a TOML boolean.
    Flag(Choice<AiConfig>),
    /// A value from a list of ids, written as the id string.
    List(Choice<AiConfig>),
    /// A whole number of minutes that may sit between the steps (`0` is
    /// `never`), written as a TOML integer. `step` moves it either way.
    Minutes {
        table: &'static str,
        key: &'static str,
        get: fn(&AiConfig) -> u32,
        set: fn(&mut AiConfig, u32),
        step: fn(u32, bool) -> u32,
    },
    /// A usage limit edited as text; `None` is `off`, and `0` or an empty
    /// field means `off`. A dollar limit counts millionths (`usd`). It is
    /// written as a TOML number, and removed from the file when it is off.
    Limit {
        table: &'static str,
        key: &'static str,
        get: fn(&AiConfig) -> Option<u64>,
        set: fn(&mut AiConfig, Option<u64>),
        usd: bool,
    },
}

impl DraftValue {
    fn table(&self) -> &'static str {
        match self {
            Self::Flag(c) | Self::List(c) => c.table,
            Self::Minutes { table, .. } | Self::Limit { table, .. } => table,
        }
    }

    fn key(&self) -> &'static str {
        match self {
            Self::Flag(c) | Self::List(c) => c.key,
            Self::Minutes { key, .. } | Self::Limit { key, .. } => key,
        }
    }

    /// The text of the row for the draft `ai`.
    fn shown(&self, ai: &AiConfig) -> Cow<'static, str> {
        match self {
            Self::Flag(c) | Self::List(c) => Cow::Borrowed(c.values[(c.get)(ai)]),
            Self::Minutes { get, .. } => match get(ai) {
                0 => Cow::Borrowed("never"),
                minutes => Cow::Owned(format!("{minutes} min")),
            },
            Self::Limit { get, usd, .. } => Cow::Owned(limit_text(get(ai), *usd)),
        }
    }

    /// Moves the draft to the next (or previous) value, wrapping.
    /// Used by `AiMenu::step_draft`, outside this module.
    pub(crate) fn step(&self, ai: &mut AiConfig, forward: bool) {
        match self {
            Self::Flag(c) | Self::List(c) => {
                let len = c.values.len();
                let now = (c.get)(ai);
                (c.set)(ai, if forward { now + 1 } else { now + len - 1 } % len);
            }
            Self::Minutes { get, set, step, .. } => set(ai, step(get(ai), forward)),
            // A limit is typed, not stepped.
            Self::Limit { .. } => {}
        }
    }

    /// The TOML value to write when `now` differs from `was`.
    fn written(&self, now: &AiConfig, was: &AiConfig) -> Option<Cow<'static, str>> {
        match self {
            Self::Flag(c) => ((c.get)(now) != (c.get)(was))
                .then(|| Cow::Borrowed(if (c.get)(now) == 1 { "true" } else { "false" })),
            Self::List(c) => {
                ((c.get)(now) != (c.get)(was)).then(|| Cow::Borrowed(c.values[(c.get)(now)]))
            }
            Self::Minutes { get, .. } => {
                (get(now) != get(was)).then(|| Cow::Owned(get(now).to_string()))
            }
            Self::Limit { get, usd, .. } => (get(now) != get(was)).then(|| {
                Cow::Owned(match get(now) {
                    None => String::new(),
                    some => limit_text(some, *usd),
                })
            }),
        }
    }
}

/// A mark a draft row can wear next to its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Badge {
    /// `on` says it needs the Linux sandbox when the system has none.
    NeedsSandbox,
}

/// A row of the AI draft, declared in one place: its value, where it sits in
/// the save order (`rank`, unique) and the optional fields.
pub struct AiChoice {
    pub value: DraftValue,
    pub rank: u8,
    /// The row can change files or run code: the caution line shows.
    pub caution: bool,
    pub badge: Option<Badge>,
    /// `t` tests the notification settings on this row.
    pub test: bool,
    /// A second key written with the first (`acknowledged`).
    pub second: Option<Second>,
}

/// The second key of a row. A row whose second key `warn`s shows `on` only
/// when both keys are true; turning it on without the second key opens the
/// privacy warning, and accepting sets both. Without `warn` the row shows its
/// own key and the second one is set elsewhere (the chat notice).
pub struct Second {
    pub key: &'static str,
    pub get: fn(&AiConfig) -> bool,
    pub set: fn(&mut AiConfig, bool),
    pub warn: bool,
    /// A consent to a newer text of the warning.
    pub renewed: Option<Renewed>,
}

/// The key that records that the current text of a row's warning was
/// accepted. A row already on keeps working without it; turning it on again
/// opens the warning.
pub struct Renewed {
    pub key: &'static str,
    pub get: fn(&AiConfig) -> bool,
    pub set: fn(&mut AiConfig, bool),
}

impl AiChoice {
    fn table(&self) -> &'static str {
        self.value.table()
    }

    fn key(&self) -> &'static str {
        self.value.key()
    }

    /// The warned second key is missing: the row reads `off`.
    fn unacknowledged(&self, ai: &AiConfig) -> bool {
        self.second.as_ref().is_some_and(|s| s.warn && !(s.get)(ai))
    }

    /// The row is off and its warning changed since it was last accepted.
    fn asks_again(&self, ai: &AiConfig) -> bool {
        let renewed = self.second.as_ref().and_then(|s| s.renewed.as_ref());
        renewed.is_some_and(|r| !(r.get)(ai)) && self.value.shown(ai) == "off"
    }

    fn shown(&self, ai: &AiConfig) -> Cow<'static, str> {
        if self.unacknowledged(ai) {
            return Cow::Borrowed("off");
        }
        self.value.shown(ai)
    }

    /// Steps the row. Returns `true` when the privacy warning must open
    /// instead, and then the draft is untouched.
    pub(crate) fn step(&self, ai: &mut AiConfig, forward: bool) -> bool {
        if self.unacknowledged(ai) || self.asks_again(ai) {
            return true;
        }
        self.value.step(ai, forward);
        false
    }

    /// Accepting the warning: the row is on and its second key is set.
    pub(crate) fn accept(&self, ai: &mut AiConfig) {
        debug_assert!(
            self.second.as_ref().is_some_and(|s| s.warn),
            "only a warned row opens the warning"
        );
        if let DraftValue::Flag(flag) = &self.value {
            (flag.set)(ai, 1);
        }
        if let Some(second) = &self.second {
            (second.set)(ai, true);
            if let Some(renewed) = &second.renewed {
                (renewed.set)(ai, true);
            }
        }
    }

    /// The edits of the row against the open config: the key, then the
    /// second key, each only when it changed.
    fn edits(&self, now: &AiConfig, was: &AiConfig) -> Vec<ConfigEdit> {
        let table = self.table();
        let first = self.value.written(now, was).map(|value| ConfigEdit {
            table,
            key: self.key(),
            value,
        });
        let second = self.second.as_ref().and_then(|s| {
            ((s.get)(now) != (s.get)(was)).then(|| ConfigEdit {
                table,
                key: s.key,
                value: Cow::Borrowed(if (s.get)(now) { "true" } else { "false" }),
            })
        });
        let renewed = self.second.as_ref().and_then(|s| {
            let r = s.renewed.as_ref()?;
            ((r.get)(now) != (r.get)(was)).then(|| ConfigEdit {
                table,
                key: r.key,
                value: Cow::Borrowed(if (r.get)(now) { "true" } else { "false" }),
            })
        });
        first.into_iter().chain(second).chain(renewed).collect()
    }
}

/// A draft flag row of the Tools tab: the six tool families.
macro_rules! family {
    ($label:literal, $toggle:ident, $key:literal, $rank:literal, $caution:literal, $badge:expr) => {
        Item {
            label: $label,
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: TOOLS_TABLE,
                    key: $key,
                    values: &["off", "on"],
                    get: |c| usize::from(c.toggle(ToolToggle::$toggle)),
                    set: |c, i| c.set_toggle(ToolToggle::$toggle, i == 1),
                }),
                rank: $rank,
                caution: $caution,
                badge: $badge,
                test: false,
                second: None,
            }),
        }
    };
}

pub enum ItemKind {
    Choice(Choice),
    /// A row of the AI draft declared by one [`AiChoice`].
    Draft(AiChoice),
    /// An `off`/`on` setting persisted as a TOML boolean (`on` is written
    /// `true`), with an empty table for a root key.
    Toggle(Choice),
    /// An AI assignment row; `None` is `Set all tasks`.
    Assign(Option<Task>),
    /// `Set all ODD + RDD roles`: every role of [`Task::ROLES`], never the
    /// five tasks of `Set all tasks`.
    AssignRoles,
    /// The running version, and the newer one when the update check found it.
    /// Not a setting: `[updates] check` stays config-only. `h`/`l` do nothing
    /// here; Enter acts only when an update is available.
    Updates,
    /// The Hugging Face account: who the saved token belongs to. Enter
    /// connects one (a masked token field), checks it or disconnects it. It
    /// never writes a config edit.
    HfAccount,
    /// The `Feedback` row of the Settings tab: Enter opens the form.
    Feedback,
    /// The `Usage (alpha)` row of the Settings tab: Enter opens the usage
    /// view. Its rows edit the AI draft, but the row itself writes nothing.
    Usage,
    /// `[build] jobs`: `auto` (shown with the count it gives here) or a
    /// count from 1 up to the cores. It changes the live config like a
    /// [`Choice`] and is written as a TOML integer, `auto` as a string.
    Jobs,
    /// The `Connectors` row of the Connectors tab: Enter opens the area.
    /// It never writes a config edit; Connect Google's append to
    /// `config.toml` is its own write, after `y` on its plan.
    Connectors,
    /// `This project`: the focused chat's git project, local only or no rule.
    /// A row of the AI draft (the project entries), written as the one entry
    /// that changed.
    Project,
}

/// The version shown on the Updates row. Tests see a fixed one, so a release
/// bump does not rewrite every snapshot.
#[cfg(not(test))]
const RUNNING_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(test)]
const RUNNING_VERSION: &str = "0.15.3";

/// The two keys a managed llama-server is saved as (`managed` and `model`),
/// for a menu save and for a turn that adopts a local model.
pub fn managed_edits(server: &crate::core::ai::config::ManagedServer) -> [ConfigEdit; 2] {
    [
        ConfigEdit {
            table: LLAMACPP_TABLE,
            key: "managed",
            value: Cow::Borrowed("true"),
        },
        ConfigEdit {
            table: LLAMACPP_TABLE,
            key: "model",
            value: Cow::Owned(server.model.to_string_lossy().into_owned()),
        },
    ]
}

impl ItemKind {
    /// Whether the row edits the AI draft, so it needs the AI section.
    const fn needs_ai(&self) -> bool {
        matches!(
            self,
            Self::Draft(_)
                | Self::Assign(_)
                | Self::AssignRoles
                | Self::HfAccount
                | Self::Usage
                | Self::Project
        )
    }
}

pub struct Item {
    pub label: &'static str,
    pub kind: ItemKind,
}

pub struct Section {
    pub title: &'static str,
    pub items: &'static [Item],
}

/// The value of the `Usage (alpha)` row: the two toggles of the draft.
fn usage_summary(ai: &AiConfig) -> String {
    let word = |on| if on { "on" } else { "off" };
    format!(
        "line {} · bar {}",
        word(ai.usage().line()),
        word(ai.usage().statusline())
    )
}

fn position_index(position: BarPosition) -> usize {
    match position {
        BarPosition::Top => 0,
        BarPosition::Bottom => 1,
    }
}

fn position_from(index: usize) -> BarPosition {
    if index == 0 {
        BarPosition::Top
    } else {
        BarPosition::Bottom
    }
}

pub static SECTIONS: &[Section] = &[Section {
    title: "Settings",
    items: &[
        Item {
            label: "Statusline position",
            kind: ItemKind::Choice(Choice {
                table: "statusline",
                key: "position",
                values: &["top", "bottom"],
                get: |c| position_index(c.bars.statusline),
                set: |c, i| c.bars.statusline = position_from(i),
            }),
        },
        Item {
            label: "Tab bar position",
            kind: ItemKind::Choice(Choice {
                table: "tabbar",
                key: "position",
                values: &["top", "bottom"],
                get: |c| position_index(c.bars.tabbar),
                set: |c, i| c.bars.tabbar = position_from(i),
            }),
        },
        Item {
            label: "Mouse",
            kind: ItemKind::Toggle(Choice {
                table: "",
                key: "mouse",
                values: &["off", "on"],
                get: |c| usize::from(c.mouse),
                set: |c, i| c.mouse = i == 1,
            }),
        },
        Item {
            label: "Build jobs",
            kind: ItemKind::Jobs,
        },
        Item {
            label: "Notify",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::List(Choice {
                    table: "ai",
                    key: "notify",
                    values: &["auto", "desktop", "bell", "off"],
                    get: |c| c.notify() as usize,
                    set: |c, i| c.set_notify(NotifyMode::ALL[i]),
                }),
                rank: 40,
                caution: false,
                badge: None,
                test: true,
                second: None,
            }),
        },
        Item {
            label: "Sound",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: "ai",
                    key: "notify_sound",
                    values: &["off", "on"],
                    get: |c| usize::from(c.notify_sound()),
                    set: |c, i| c.set_notify_sound(i == 1),
                }),
                rank: 50,
                caution: false,
                badge: None,
                test: true,
                second: None,
            }),
        },
        Item {
            label: "llama-server idle",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Minutes {
                    table: LLAMACPP_TABLE,
                    key: "idle_minutes",
                    get: |c| c.managed_options().idle_minutes,
                    set: |c, minutes| c.set_idle_minutes(minutes),
                    step: cycled_idle,
                },
                rank: 90,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        Item {
            label: USAGE_LABEL,
            kind: ItemKind::Usage,
        },
        Item {
            label: "Updates",
            kind: ItemKind::Updates,
        },
        Item {
            label: "Feedback",
            kind: ItemKind::Feedback,
        },
    ],
}];

const USAGE_LABEL: &str = "Usage (alpha)";

/// A draft row of the usage view.
macro_rules! usage_row {
    ($label:literal, $value:expr, $rank:literal) => {
        Item {
            label: $label,
            kind: ItemKind::Draft(AiChoice {
                value: $value,
                rank: $rank,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        }
    };
}

/// A `subscription` / `per-token` row for the CLI engine at `$at`.
macro_rules! billing_row {
    ($label:literal, $key:literal, $at:literal, $rank:literal) => {
        usage_row!(
            $label,
            DraftValue::List(Choice {
                table: BILLING_TABLE,
                key: $key,
                values: &["subscription", "per-token"],
                get: |c| usize::from(c.usage().billing_at($at) == Billing::PerToken),
                set: |c, i| c
                    .usage_mut()
                    .set_billing_at($at, [Billing::Subscription, Billing::PerToken][i]),
            }),
            $rank
        )
    };
}

/// A limit row of the usage view (`usd`: dollars, else tokens).
macro_rules! limit_row {
    ($label:literal, $key:literal, $get:ident, $set:ident, $usd:literal, $rank:literal) => {
        usage_row!(
            $label,
            DraftValue::Limit {
                table: USAGE_TABLE,
                key: $key,
                get: |c| c.usage().$get(),
                set: |c, limit| c.usage_mut().$set(limit),
                usd: $usd,
            },
            $rank
        )
    };
}

/// The usage view: what is shown, how each CLI engine is billed and the
/// limits that add a note. The rows are not in a tab: the
/// `Usage (alpha)` row of Settings opens them.
pub static USAGE_SECTION: Section = Section {
    title: USAGE_LABEL,
    items: &[
        usage_row!(
            "Usage line",
            DraftValue::Flag(Choice {
                table: USAGE_TABLE,
                key: "line",
                values: &["off", "on"],
                get: |c| usize::from(c.usage().line()),
                set: |c, i| c.usage_mut().set_line(i == 1),
            }),
            100
        ),
        usage_row!(
            "Usage in bar",
            DraftValue::Flag(Choice {
                table: USAGE_TABLE,
                key: "statusline",
                values: &["off", "on"],
                get: |c| usize::from(c.usage().statusline()),
                set: |c, i| c.usage_mut().set_statusline(i == 1),
            }),
            101
        ),
        billing_row!("claude billing", "claude", 0, 102),
        billing_row!("codex billing", "codex", 1, 103),
        billing_row!("gemini billing", "gemini", 2, 104),
        limit_row!(
            "Turn tokens",
            "turn_tokens",
            turn_tokens,
            set_turn_tokens,
            false,
            105
        ),
        limit_row!(
            "Day tokens",
            "day_tokens",
            day_tokens,
            set_day_tokens,
            false,
            106
        ),
        limit_row!(
            "Day $",
            "day_usd",
            day_usd_micros,
            set_day_usd_micros,
            true,
            107
        ),
    ],
};

/// The Models tab: the task rows (their labels are the task ids; their key
/// path is `Task::table`), then the `ODD + RDD roles` section (its title is
/// drawn, never selected) and the `Hugging Face` account.
pub static MODELS_SECTIONS: [Section; 2] = [
    Section {
        title: "Models",
        items: &[
            Item {
                label: "Set all tasks",
                kind: ItemKind::Assign(None),
            },
            Item {
                label: "general",
                kind: ItemKind::Assign(Some(Task::General)),
            },
            Item {
                label: "code",
                kind: ItemKind::Assign(Some(Task::Code)),
            },
            Item {
                label: "chat",
                kind: ItemKind::Assign(Some(Task::Chat)),
            },
            Item {
                label: "review",
                kind: ItemKind::Assign(Some(Task::Review)),
            },
            Item {
                label: "summarize",
                kind: ItemKind::Assign(Some(Task::Summarize)),
            },
            Item {
                label: "orchestrate",
                kind: ItemKind::Assign(Some(Task::Orchestrate)),
            },
            Item {
                label: "simple",
                kind: ItemKind::Assign(Some(Task::Simple)),
            },
        ],
    },
    Section {
        title: "ODD + RDD roles",
        items: &[
            Item {
                label: "Set all ODD + RDD roles",
                kind: ItemKind::AssignRoles,
            },
            Item {
                label: "coordinator",
                kind: ItemKind::Assign(Some(Task::Coordinator)),
            },
            Item {
                label: "implement-code",
                kind: ItemKind::Assign(Some(Task::ImplementCode)),
            },
            Item {
                label: "implement-simple",
                kind: ItemKind::Assign(Some(Task::ImplementSimple)),
            },
            Item {
                label: "risk-lens",
                kind: ItemKind::Assign(Some(Task::RiskLens)),
            },
            Item {
                label: "resilience-lens",
                kind: ItemKind::Assign(Some(Task::ResilienceLens)),
            },
            Item {
                label: "readability-lens",
                kind: ItemKind::Assign(Some(Task::ReadabilityLens)),
            },
            Item {
                label: "reliability-lens",
                kind: ItemKind::Assign(Some(Task::ReliabilityLens)),
            },
            Item {
                label: "refuter",
                kind: ItemKind::Assign(Some(Task::Refuter)),
            },
            Item {
                label: "corrector",
                kind: ItemKind::Assign(Some(Task::Corrector)),
            },
            Item {
                label: "judge-a",
                kind: ItemKind::Assign(Some(Task::JudgeA)),
            },
            Item {
                label: "judge-b",
                kind: ItemKind::Assign(Some(Task::JudgeB)),
            },
            Item {
                label: "Hugging Face",
                kind: ItemKind::HfAccount,
            },
            Item {
                label: "Local only",
                kind: ItemKind::Draft(AiChoice {
                    value: DraftValue::Flag(Choice {
                        table: "ai",
                        key: "local_only",
                        values: &["off", "on"],
                        get: |c| usize::from(c.local_only()),
                        set: |c, i| c.set_local_only(i == 1),
                    }),
                    rank: 110,
                    caution: false,
                    badge: None,
                    test: false,
                    second: None,
                }),
            },
        ],
    },
];

/// The Connectors tab: one row that opens the area.
pub static CONNECTORS_SECTION: Section = Section {
    title: "Connectors",
    items: &[Item {
        label: "Connectors",
        kind: ItemKind::Connectors,
    }],
};

/// The Tools tab: the tools switch, the six family switches, `Approval` and
/// the `Orchestrator` gate.
pub static TOOLS_SECTION: Section = Section {
    title: "Tools",
    items: &[
        Item {
            label: "Tools",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: TOOLS_TABLE,
                    key: "enabled",
                    values: &["off", "on"],
                    get: |c| usize::from(c.tools_enabled()),
                    set: |c, i| c.set_tools_enabled(i == 1),
                }),
                rank: 60,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        family!("Search", Search, "search", 61, false, None),
        family!("Write", Write, "write", 62, true, None),
        family!("Exec", Exec, "exec", 63, true, Some(Badge::NeedsSandbox)),
        family!("Git", Git, "git", 64, false, None),
        family!("Git write", GitWrite, "git_write", 65, true, None),
        // Not `caution`: that line says a family can change files or run code,
        // and these tools only read. The row has its own hint (`GITHUB_HINT`).
        family!("GitHub", Github, "github", 66, false, None),
        family!("Issue draft", IssueDraft, "issue_draft", 67, false, None),
        family!("Board", Board, "board", 68, false, None),
        Item {
            label: "Approval",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::List(Choice {
                    table: TOOLS_TABLE,
                    key: "approval",
                    values: &["ask", "run"],
                    get: |c| c.approval() as usize,
                    set: |c, i| c.set_approval(ApprovalMode::ALL[i]),
                }),
                rank: 70,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        Item {
            label: "Orchestrator",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: ORCHESTRATOR_TABLE,
                    key: "enabled",
                    values: &["off", "on"],
                    get: |c| usize::from(c.orchestrator.enabled),
                    set: |c, i| c.orchestrator.enabled = i == 1,
                }),
                rank: 80,
                caution: false,
                badge: None,
                test: false,
                second: Some(Second {
                    key: "acknowledged",
                    get: |c| c.orchestrator.acknowledged,
                    set: |c, on| c.orchestrator.acknowledged = on,
                    warn: false,
                    renewed: None,
                }),
            }),
        },
    ],
};

/// The Chat tab: `Profile`, `Context`, `Memory` and `Local memory`.
pub static CHAT_SECTION: Section = Section {
    title: "Chat",
    items: &[
        Item {
            label: "Profile",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::List(Choice {
                    table: "ai",
                    key: "profile",
                    values: &["analyst", "programmer"],
                    get: |c| c.profile() as usize,
                    set: |c, i| c.set_profile(Profile::ALL[i]),
                }),
                rank: 10,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        Item {
            label: "Context",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: "ai",
                    key: "context",
                    values: &["off", "on"],
                    get: |c| usize::from(c.context()),
                    set: |c, i| c.set_context(i == 1),
                }),
                rank: 20,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        Item {
            label: "Memory",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: MEMORY_TABLE,
                    key: "enabled",
                    values: &["off", "on"],
                    get: |c| usize::from(c.memory.enabled),
                    set: |c, i| c.memory.enabled = i == 1,
                }),
                rank: 30,
                caution: false,
                badge: None,
                test: false,
                second: Some(Second {
                    key: "acknowledged",
                    get: |c| c.memory.acknowledged,
                    set: |c, on| c.memory.acknowledged = on,
                    warn: true,
                    renewed: Some(Renewed {
                        key: "mirror_acknowledged",
                        get: |c| c.memory.mirror_acknowledged,
                        set: |c, on| c.memory.mirror_acknowledged = on,
                    }),
                }),
            }),
        },
        Item {
            label: "Local memory",
            kind: ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(Choice {
                    table: MEMORY_TABLE,
                    key: "local",
                    values: &["off", "on"],
                    get: |c| usize::from(c.memory.local),
                    set: |c, i| c.memory.local = i == 1,
                }),
                rank: 35,
                caution: false,
                badge: None,
                test: false,
                second: None,
            }),
        },
        Item {
            label: "This project",
            kind: ItemKind::Project,
        },
    ],
};

/// A group of sections shown under one label of the tab bar. Sections are
/// not titled when the menu is tabbed: the bar names them.
pub struct Tab {
    pub label: &'static str,
    pub sections: &'static [Section],
    /// The tab only exists when the menu has the AI section.
    pub needs_ai: bool,
    /// The update note and the `*` of the update live on this tab.
    pub note: bool,
    /// The tab reserves a row for the caution of the selected row.
    pub caution: bool,
}

/// Number of entries of [`TABS`].
pub const TAB_COUNT: usize = 5;

/// The tabs of the menu, in bar order. Their place here is their number for
/// the jump keys (`1` to `5`). A tab with no rows is hidden, so Connectors
/// stays out of the bar until MCP gives it rows. A new tab is one entry here
/// plus a bump of [`TAB_COUNT`]; the compiler enforces the pair.
pub static TABS: [Tab; TAB_COUNT] = [
    Tab {
        label: "Settings",
        sections: SECTIONS,
        needs_ai: false,
        note: true,
        caution: false,
    },
    Tab {
        label: "Models",
        sections: &MODELS_SECTIONS,
        needs_ai: true,
        note: false,
        caution: false,
    },
    Tab {
        label: "Tools",
        sections: std::slice::from_ref(&TOOLS_SECTION),
        needs_ai: true,
        note: false,
        caution: true,
    },
    Tab {
        label: "Connectors",
        sections: std::slice::from_ref(&CONNECTORS_SECTION),
        needs_ai: true,
        note: false,
        caution: false,
    },
    Tab {
        label: "Chat",
        sections: std::slice::from_ref(&CHAT_SECTION),
        needs_ai: true,
        note: false,
        caution: false,
    },
];

#[cfg(test)]
thread_local! {
    /// A tab table a test swaps in, for the tabs that have no rows yet.
    static TEST_TABS: std::cell::Cell<Option<&'static [Tab]>> =
        const { std::cell::Cell::new(None) };
}

/// The tab table in force: [`TABS`], or a test table.
fn table() -> &'static [Tab] {
    #[cfg(test)]
    if let Some(tabs) = TEST_TABS.with(std::cell::Cell::get) {
        return tabs;
    }
    &TABS
}

/// Whether the row shows: the AI-only rows need the AI section.
fn row_shown(item: &Item, has_ai: bool) -> bool {
    has_ai || !item.kind.needs_ai()
}

/// Whether a tab is visible: it has the AI section it needs and at least one
/// row to show. A tab with no rows (Connectors today) stays out of the bar
/// and out of reach of Tab, and appears by itself with its first row.
fn tab_shown(tab: &Tab, has_ai: bool) -> bool {
    (has_ai || !tab.needs_ai)
        && tab
            .sections
            .iter()
            .flat_map(|section| section.items.iter())
            .any(|item| row_shown(item, has_ai))
}

/// The selectable settings, in table order.
fn choices() -> impl Iterator<Item = (&'static Item, &'static Choice)> {
    SECTIONS
        .iter()
        .flat_map(|section| section.items.iter())
        .filter_map(|item| match &item.kind {
            ItemKind::Choice(choice) | ItemKind::Toggle(choice) => Some((item, choice)),
            ItemKind::Assign(_)
            | ItemKind::AssignRoles
            | ItemKind::Draft(_)
            | ItemKind::Updates
            | ItemKind::HfAccount
            | ItemKind::Feedback
            | ItemKind::Usage
            | ItemKind::Connectors
            | ItemKind::Project
            | ItemKind::Jobs => None,
        })
}

/// Rows around the popup body: two borders, the blank row and the footer.
pub const CHROME: u16 = 4;
/// The tab bar takes one row at the top of the body when the menu is tabbed.
pub const TAB_BAR: usize = 1;
/// The caution under the Tools tab for a family that can change files or run code.
const CAUTION: &str = "Can change files or run code";
/// What the footer says when `This project` is flipped with no git project.
const NOTICE_NO_PROJECT: &str = "This project: focus a chat inside a git repository";
/// What the footer says on `r` while local-only mode is on.
const UPDATES_OFF: &str = "update checks are off while local only is on";
/// What the footer says on `r` when `[updates] check` is false.
const CHECK_OFF: &str = "update checks are off";
/// What the footer says on `r` while the mode is saved on and the draft is off.
const UPDATES_OFF_UNTIL_SAVE: &str = "update checks stay off until you save: local only is on now";
/// The end of the Updates value while local-only mode is on.
const UPDATES_OFF_SUFFIX: &str = " · checks off: local only";

/// Whether `kind` is the GitHub switch of the Tools tab.
fn is_github_row(kind: Option<&ItemKind>) -> bool {
    matches!(
        kind,
        Some(ItemKind::Draft(AiChoice {
            value: DraftValue::Flag(flag),
            ..
        })) if flag.key == "github"
    )
}

/// The line of the GitHub row: alone it reads, and with Write on it also
/// offers the writes to GitHub, each one asked. ASCII.
const GITHUB_HINT: &str = "Issues, PRs, /github; with Write also posts, asking";
/// The line of the Git row: what reaches the workers too (#973). ASCII.
const GIT_HINT: &str = "Reads status, diff, log; workers get it too";
/// The caution of the Git write row: it changes the repository in a chat; a
/// worker may also stage and commit, asking you each time, and delete merged
/// local branches (#973, #979, #986). ASCII.
const GIT_WRITE_HINT: &str = "Changes files; workers may commit, delete branches";
/// The line of the Approval row: the mode is per chat and `run` runs only
/// these verbs, those of `exec::SPECS` (a test keeps them equal). ASCII.
pub(crate) const APPROVAL_HINT: &str = "ask: y runs; run: safe reads alone, rest y; per chat";
/// Lines of the caution, reserved at the foot of the Tools tab so the popup
/// does not change size when it appears.
pub const CAUTION_ROWS: usize = 1;
/// Lines of the update note (see [`MenuState::update_note`]).
pub const NOTE_ROWS: usize = 2;
/// The privacy warning: a title, the facts, a blank row and the prompt.
const WARNING_ROWS: usize = WARNING_TEXT.len() + 3;
/// The body under the tab bar is fixed: the popup never jumps between the
/// tabs, the picker (a title and `VIEW` rows), the custom field and the
/// privacy warning. It is the maximum over every view, so adding a row grows
/// the popup instead of overflowing it. The Settings tab with its update
/// note is the binding term; a test keeps this equal to the tallest view.
pub const VIEW_BODY: usize = view_body();
/// The whole body of the tabbed popup: the bar and the tallest view.
pub const MENU_BODY: usize = TAB_BAR + VIEW_BODY;

/// The most rows a tab draws at once: the popup still fits 80 x 24.
const TAB_ROWS: usize = 14;

/// The window of a tab longer than [`TAB_ROWS`]: centred on the selected row,
/// the hidden rows counted on the edge they lie past.
fn scrolled(mut rows: Vec<Row>) -> Vec<Row> {
    let len = rows.len();
    if len <= TAB_ROWS {
        return rows;
    }
    let at = rows
        .iter()
        .position(|row| matches!(row, Row::Item { selected: true, .. }));
    let start = at
        .unwrap_or(0)
        .saturating_sub(TAB_ROWS / 2)
        .min(len - TAB_ROWS);
    let below = len - start - TAB_ROWS;
    let mut shown: Vec<Row> = rows.drain(start..start + TAB_ROWS).collect();
    let more = |hidden: usize, way: &str| Row::Text(Cow::Owned(format!("  {hidden} more {way}")));
    // The edge row itself is hidden by the line that counts.
    if start > 0 {
        shown[0] = more(start + 1, "above");
    }
    if below > 0 {
        shown[TAB_ROWS - 1] = more(below + 1, "below");
    }
    shown
}

/// The tallest view, from the descriptor tables.
const fn view_body() -> usize {
    // The picker (a title and its window), the warning, the custom field (a
    // title and the field).
    let mut rows = 1 + crate::core::ai::picker::VIEW;
    if WARNING_ROWS > rows {
        rows = WARNING_ROWS;
    }
    if 2 > rows {
        rows = 2;
    }
    // A tab: its items, and the update note after a gap when it has one.
    let mut tab = 0;
    while tab < TABS.len() {
        let mut items = 0;
        let mut section = 0;
        while section < TABS[tab].sections.len() {
            // A section after the first draws its title as a row.
            items += TABS[tab].sections[section].items.len() + (section > 0) as usize;
            section += 1;
        }
        if TABS[tab].note {
            items += 1 + NOTE_ROWS;
        }
        if TABS[tab].caution {
            items += CAUTION_ROWS;
        }
        // A longer tab scrolls instead of growing the popup.
        if items > TAB_ROWS {
            items = TAB_ROWS;
        }
        if items > rows {
            rows = items;
        }
        tab += 1;
    }
    rows
}
/// Smallest width that still shows the full popup.
pub const MIN_WIDTH: u16 = 24;

/// Whether a `width` x `height` screen is big enough for the full popup of
/// `rows` body rows (the blank row is the first thing dropped, so the height
/// may lose one). Below it the popup is a one-line fallback.
pub fn fits_size(width: u16, height: u16, rows: usize) -> bool {
    width >= MIN_WIDTH && usize::from(height) >= rows + usize::from(CHROME) - 1
}

/// Widest popup wanted without an AI section.
pub const WANT_WIDTH: u16 = 51;
/// With the AI section the `r refresh` hint needs eleven more columns.
pub const WANT_WIDTH_AI: u16 = 62;

/// `want_w` x `want_h` centred in `area`, clamped to the area.
pub fn popup_area(area: Rect, want_w: u16, want_h: u16) -> Rect {
    let width = want_w.min(area.width);
    let height = want_h.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// Where the full popup is drawn. The renderer and the click hit-test both
/// read it, so a click finds the row drawn under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PopupLayout {
    /// The box, borders included.
    pub popup: Rect,
    /// Inside the borders: the tab bar, the body, the blank row, the footer.
    pub inner: Rect,
    /// Body rows: the bar and the tallest view when tabbed, else the rows.
    pub body: usize,
    /// Rows of the update note added under a single-tab body.
    pub extra: usize,
    /// The screen row of body row 0 (under the tab bar when tabbed).
    pub first_row: u16,
}

/// The layout of a popup of `rows` rows on `screen`, or `None` when only
/// the one-line fallback is drawn. `note` is the update note's line count.
pub fn popup_layout(
    screen: Rect,
    rows: usize,
    tabbed: bool,
    ai: bool,
    note: usize,
) -> Option<PopupLayout> {
    // Tabbed, the body is fixed (the bar and the tallest view); with a
    // single tab it is just the rows, as before tabs existed.
    let body = if tabbed {
        MENU_BODY.max(TAB_BAR + rows)
    } else {
        rows
    };
    if !fits_size(screen.width, screen.height, body) {
        return None;
    }
    let want_width = if ai { WANT_WIDTH_AI } else { WANT_WIDTH };
    // Tabbed, the update note lives inside the fixed body. Single tab, it
    // is extra rows: it never makes the popup fall back.
    let extra = if tabbed { 0 } else { note };
    let popup = popup_area(screen, want_width, (body + extra) as u16 + CHROME);
    let inner = Rect {
        x: popup.x + 1,
        y: popup.y + 1,
        width: popup.width.saturating_sub(2),
        height: popup.height.saturating_sub(2),
    };
    let bar = if tabbed { TAB_BAR as u16 } else { 0 };
    Some(PopupLayout {
        popup,
        inner,
        body,
        extra,
        first_row: inner.y + bar,
    })
}

/// What a key did, for the app to act on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MenuCommand {
    None,
    /// The live config changed: relayout.
    Changed,
    Save,
    Cancel,
    /// Run the engine detection again.
    Refresh,
    /// Put this text on the clipboard (the full reason behind a degraded
    /// engine or a failed model listing).
    Copy(String),
    /// Enter on the Updates row with a newer version known: the app decides
    /// between installing it and showing the command.
    Update,
    /// `r` on the Updates row: ask crates.io now, whatever the cache says.
    /// The answer comes back as a late result of the check.
    CheckUpdate,
    /// Fire one notification now, with the mode and sound flag shown in the
    /// menu (saved or not), ignoring the focus rule.
    TestNotify {
        mode: NotifyMode,
        sound: bool,
    },
    /// Send this request to the Hub; the reply comes back through
    /// [`MenuState::hub_reply`].
    HubAsk(Ask),
    /// Run this llama-server install step; the reply comes back through
    /// [`MenuState::install_reply`].
    Install(InstallAsk),
    /// Delete this model; the runtime answers through
    /// [`MenuState::delete_reply`].
    DeleteModel(DeleteAsk),
    /// Measure this llama.cpp file for the Delete screen; the runtime
    /// answers through [`MenuState::delete_measured`].
    MeasureModel(DeleteAsk),
    /// Start this Hugging Face download (`y` on the Confirm screen).
    Download(Box<Job>),
    /// Stop the download that runs (Hugging Face or Ollama).
    CancelDownload,
    /// Send this request to the Ollama library; the reply comes back
    /// through [`MenuState::ollama_reply`].
    OllamaAsk(ollama_lib::Ask),
    /// Start this Ollama pull (`y` on the Ollama Confirm screen).
    Pull(Box<Pull>),
    /// Connect, check or disconnect the Hugging Face account; the answer
    /// comes back through [`MenuState::account_reply`].
    HfAccount(AccountAsk),
    /// Open this link in the browser. Only made when the host has an
    /// opener (see [`MenuState::with_opener`]); without one the link is a
    /// [`MenuCommand::Copy`].
    Open(String),
    /// Probe this declared server (the `y` was answered); the report comes
    /// back through the app, one `AppEvent::McpProbe`.
    Probe(Box<crate::core::ai::config::McpServer>),
    /// Esc while a probe runs: stop it.
    CancelProbe,
    /// Run this catalog install or login line in a new shell tab (the `y`
    /// was answered, with the full line on screen): it is typed there and
    /// sent with Enter.
    Connector(String),
    /// The Connectors area opened: read `config.toml` and which values
    /// `secrets.toml` holds; the answer comes back as [`MenuState::presence_reply`].
    LoadPresence,
    /// A confirmed secret field: save this one value of this server's table
    /// of `secrets.toml` (mcp-secrets, Menu save). The reply comes back through
    /// [`MenuState::secret_reply`].
    SaveSecret {
        server: &'static str,
        name: &'static str,
        value: SecretText,
    },
    /// A confirmed OAuth client form: write `google-oauth-client.json`
    /// (mcp-secrets, OAuth client file). `replace` is the user's `y` over an
    /// existing file. The reply comes back through [`MenuState::secret_reply`].
    SaveClient {
        id: String,
        secret: SecretText,
        replace: bool,
    },
    /// `y` on the backup deletion prompt; the reply comes back through
    /// [`MenuState::backup_reply`].
    DeleteBackup,
    /// `g` on `gsc`: check the client file and `uv`, and build the login
    /// line; the answer comes back through [`MenuState::link_reply`].
    LinkGsc(crate::core::ai::mcp_catalog::gsc::Plan),
    /// `y` on the prompt of Link with Google for `google`: start the link
    /// session of this declared server. Its steps come back through
    /// [`MenuState::link_step`]; Esc stops it with [`MenuCommand::CancelProbe`].
    LinkGoogle {
        server: Box<crate::core::ai::config::McpServer>,
        ask: crate::core::ai::mcp_catalog::link::Ask,
    },
    /// `n` on the Connect Google screen: read the client, `config.toml` and
    /// `secrets.toml` as they are now and plan the write (nothing is
    /// written); the answer comes back through [`MenuState::google_plan`].
    PlanGoogle(crate::core::ai::mcp_catalog::connect::Ask),
    /// `y` on the plan Connect Google showed: write it (openspec change
    /// `google-connect`). The answer comes back through
    /// [`MenuState::google_connected`].
    ConnectGoogle(Box<crate::core::config_append::Connect>),
    /// `y` on the proposal of a new approval level for a declared catalog
    /// entry: write that one `approval` key in `config.toml`, while the file
    /// still has the bytes of digest `expected` (those the screen was shown).
    /// The answer comes back through [`MenuState::approval_reply`].
    EditApproval {
        name: String,
        level: crate::core::ai::config::McpApproval,
        expected: Option<[u8; 32]>,
    },
    /// Send this Feedback request with `gh` (find similar issues, create,
    /// or comment); the answer comes back through
    /// [`MenuState::feedback_reply`].
    SendIssue(Box<feedback::Request>),
}

/// Footer notices of the tab keys: a refused key always says why.
const NOTICE_RANGE: &str = "Tabs are 1-5";
const NOTICE_ONE_TAB: &str = "No other tabs";
/// The field opened late for a refused token.
const NOTICE_TOKEN_REFUSED: &str = "Hugging Face token refused";
const NOTICE_NO_AI: &str = "No AI section";

const HINT_SETTINGS: &str = "j/k move · h/l change · s save · Esc cancel";
const HINT_NOTIFY: &str = "j/k move · h/l change · t test · s save · Esc cancel";
const HINT_TASK: &str = "j/k move · Enter pick · r refresh · s save · Esc cancel";
const HINT_PICKER: &str = "j/k move · Enter choose · r refresh · Esc back · s save";
/// The row can be deleted: `r` gives up its place to fit the popup, and
/// works all the same.
const HINT_PICKER_DELETE: &str = "j/k move · Enter choose · d delete · Esc back · s save";
const HINT_NOTE: &str = "Enter or y copies the full reason · Esc back";
const HINT_ENGINE_REFUSED: &str = "j/k move · y copies the reason · Esc back";
const HINT_ENGINE_REASON: &str = "j/k move · Enter choose · y copies the reason · Esc back";
const NOTICE_USAGE_KEY: &str = "Esc first to leave Usage";
const HINT_USAGE: &str = "j/k move · h/l change · Enter edit · s save · Esc back";
const HINT_WARNING: &str = "y accept (then s to save) · any other key declines";
/// The privacy warning: what goes to engram and who can read it there, each
/// line short enough for the AI popup width.
const WARNING_TEXT: [&str; 11] = [
    "Notes you save go to engram. lazarobox also copies",
    "your own trusted project notes there, never in",
    "local-only mode. A copy is not removed when a note is",
    "replaced or edited by hand. Outside lazarobox's",
    "private store (0600): readable by every local process,",
    "every agent that uses engram, and taken by",
    "engram sync (or cloud, if you set it up) too.",
    "lazarobox cannot restrict that.",
    "Notes stay in engram until you delete them, and",
    "secret redaction is best effort.",
    "Once saved, this note is not shown again.",
];
/// The narrowest popup that shows [`WARNING_TEXT`] whole: the longest line,
/// the borders and a space on each side.
pub const WARNING_WIDTH: u16 = {
    let (mut widest, mut i) = (0, 0);
    while i < WARNING_TEXT.len() {
        if WARNING_TEXT[i].len() > widest {
            widest = WARNING_TEXT[i].len();
        }
        i += 1;
    }
    widest as u16 + 4
};
const WARNING_PROMPT: &str = "Turn memory on? (y/n)";
const HINT_FEEDBACK_ROW: &str = "Enter open · j/k move · s save · Esc cancel";
/// The value of the `Feedback` row.
const FEEDBACK_VALUE: &str = "bug report or idea";
const HINT_CUSTOM: &str = "type a model · Enter ok · Ctrl+U clear · Esc back";

/// Why a picker row cannot be chosen: its mark, or the text of an
/// explanation row. A saved model of an engine that is gone has no mark.
fn disabled_reason(row: &PickRow) -> &str {
    match row.mark {
        Mark::DownloadRequired => "download required",
        Mark::NotServed => "not served",
        Mark::Checking => "checking…",
        _ if row.key == PickKey::Info => &row.label,
        _ if matches!(row.key, PickKey::Note { .. }) => &row.label,
        // An engine row is disabled only when chat has no adapter for it.
        Mark::Status(ref status) if matches!(row.key, PickKey::Engine(_)) => status,
        _ => "engine not detected",
    }
}

/// The footer of the popup: the widget only styles it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Footer<'a> {
    Error(&'a str),
    Hint(Cow<'static, str>),
}

/// One line of the popup body.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Row {
    Title(Cow<'static, str>),
    Item {
        label: &'static str,
        value: Option<Cow<'static, str>>,
        selected: bool,
        enabled: bool,
    },
    /// A picker row: the cursor row is `selected`, the current assignment of
    /// the target is `current`, a row that cannot be chosen is not `enabled`.
    Pick {
        label: String,
        mark: Mark,
        tools: Option<ToolMark>,
        selected: bool,
        enabled: bool,
        current: bool,
    },
    /// A limit being typed: the renderer keeps the label when it fits next to
    /// the value and gives it up for the value (clipped on the left, so the
    /// cursor stays) when it does not.
    Edit {
        label: &'static str,
        value: String,
        selected: bool,
    },
    /// The custom model field and its buffer.
    Field(String),
    /// A plain line of text (the privacy warning).
    Text(Cow<'static, str>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MenuState {
    selected: Option<usize>,
    /// The active tab, as its position in [`TABS`] (hidden tabs count), so a
    /// digit and a cursor memory mean the same tab whatever is visible.
    tab: usize,
    /// The remembered cursor of each tab, by its position in [`TABS`].
    tab_cursor: [usize; TAB_COUNT],
    /// Why the last tab key did nothing; shown in the footer until the next
    /// press.
    notice: Option<String>,
    original: Config,
    error: Option<String>,
    /// What the last copy did, shown in the footer until the next press.
    copied: Option<String>,
    /// What the last notification test did; shown on the Notify and Sound
    /// rows until the menu closes.
    test_report: Option<String>,
    ai: Option<AiMenu>,
    /// A detection run is in flight.
    checking: bool,
    /// The terminal size at the last key, `None` before the app gave one.
    term: Option<(u16, u16)>,
    /// The newer version the update check found. Only ever shown as text.
    update: Option<String>,
    /// A check asked with `r` is in flight (the `checking…` cue).
    checking_update: bool,
    /// The version this binary is, for the Updates row.
    current: String,
    /// The install command is on the footer, ready to copy.
    command_shown: Option<crate::core::update::Fallback>,
    /// The version an install in this run put on disk; the running binary is
    /// still the old one, so the row says so until the restart.
    installed: Option<String>,
    /// The `Hugging Face` row of the Models tab.
    account: account::Account,
    /// What the Feedback form attaches.
    facts: feedback::Facts,
    /// The Feedback form, while it is open.
    feedback: Option<feedback::Feedback>,
    /// The cursor row of the usage view, while it is open.
    usage: Option<usize>,
    /// The text of the limit being edited in the usage view.
    limit_edit: Option<String>,
    /// The form is done: the view says what became of it until Esc.
    feedback_done: Option<Done>,
    /// The host has a program that opens links in the browser.
    opener: bool,
    /// The system has no Landlock jail, so commands will be refused (D18).
    /// Unknown counts as fine: only the app, which probed, says otherwise.
    no_sandbox: bool,
    /// What the `Build jobs` row works `auto` out from.
    build_machine: build_jobs::Machine,
    /// The Connectors area and what it knows.
    connectors: connectors::Connectors,
}

/// The view that replaces the rows while it is open. One `sub_view()` picks
/// it, and `rows`, `on_key`, `footer`, `on_paste` and `in_sub_level` each
/// `match` it exhaustively, so a new view is one variant and the compiler lists
/// the sites. The Hugging Face `y/n` prompt is not a view: it is a footer over
/// the normal rows and stays a pre-check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SubView {
    Warning,
    Picker,
    AccountField,
    Feedback,
    Usage,
    Connectors,
}

/// What became of the Feedback form.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Done {
    /// Ctrl+O, with no opener: the link was copied.
    Copied,
    /// Ctrl+O: the link was opened.
    Opened,
    /// Ctrl+S: the issue was created, at this link.
    Sent(String),
    /// Enter on a similar issue: the report was added to it, at this link.
    Commented(String),
    /// Ctrl+S found no `gh`: the link was opened instead.
    NoGhOpened,
    /// Ctrl+S found no `gh` and the host has no opener: the link was
    /// copied instead.
    NoGhCopied,
}

impl MenuState {
    pub fn open(original: &Config) -> Self {
        Self {
            selected: (SECTIONS.iter().any(|s| !s.items.is_empty())).then_some(0),
            tab: 0,
            tab_cursor: [0; TAB_COUNT],
            notice: None,
            original: *original,
            error: None,
            test_report: None,
            copied: None,
            ai: None,
            checking: false,
            term: None,
            update: None,
            checking_update: false,
            current: RUNNING_VERSION.to_owned(),
            command_shown: None,
            installed: None,
            account: account::Account::default(),
            facts: feedback::Facts {
                version: RUNNING_VERSION.to_owned(),
                ..feedback::Facts::default()
            },
            feedback: None,
            usage: None,
            limit_edit: None,
            feedback_done: None,
            opener: false,
            no_sandbox: false,
            build_machine: build_jobs::Machine::default(),
            connectors: connectors::Connectors::default(),
        }
    }

    /// The servers loaded at startup, this session's probe reports and the
    /// path of `config.toml`, for the Connectors area.
    pub fn with_connectors(
        mut self,
        servers: Vec<crate::core::ai::config::McpServer>,
        probes: Vec<Probed>,
        config_path: Option<std::path::PathBuf>,
    ) -> Self {
        self.connectors = connectors::Connectors::new(servers, probes, config_path);
        self
    }

    /// What the runtime read when the area opened (D20).
    pub fn presence_reply(&mut self, presence: Presence) {
        self.connectors.presence_reply(presence);
    }

    /// What the save of a secret field answered: the notice either way.
    pub fn secret_reply(&mut self, reply: Result<String, String>) -> MenuCommand {
        let client = |notice: &String| notice.contains(CLIENT_FILE);
        if reply.as_ref().is_ok_and(client) {
            self.connectors.client_saved();
        }
        self.connectors
            .saved(reply.as_ref().is_ok_and(|n| !client(n)));
        // A file that appeared since the area read the disk: read again, so
        // the next form asks to replace it.
        let stale = reply
            .as_ref()
            .is_err_and(|n| *n == Refusal::Exists.notice_of(CLIENT_FILE));
        let command = self.backup_reply(reply);
        if stale {
            MenuCommand::LoadPresence
        } else {
            command
        }
    }

    /// What the deletion of the backup answered: the files are read again
    /// after a success, so the states and the `d` row follow the disk.
    pub fn backup_reply(&mut self, reply: Result<String, String>) -> MenuCommand {
        let ok = reply.is_ok();
        self.notice = Some(reply.unwrap_or_else(|notice| notice));
        if ok {
            MenuCommand::LoadPresence
        } else {
            MenuCommand::None
        }
    }

    /// Tests: the pin of the lazarobox client, which the build leaves empty.
    #[cfg(test)]
    pub(crate) fn set_client_pin(&mut self, pin: Option<&'static str>) {
        self.connectors.pin = pin;
    }

    /// What the checks of Link with Google answered: the line to confirm, or
    /// the notice of the check that failed.
    pub fn link_reply(
        &mut self,
        reply: Result<String, String>,
        said: Option<String>,
    ) -> MenuCommand {
        let room = self.connectors_room();
        if let Some(notice) = self.connectors.link_reply(reply, said, room) {
            self.notice = notice;
        }
        MenuCommand::None
    }

    /// What the runtime read of the OAuth client file for Connect Google:
    /// its id, `None` when there is no file, or why it is refused.
    pub fn google_client(&mut self, reply: Result<Option<String>, String>) {
        self.connectors.google_client(reply);
    }

    /// The plan Connect Google asked for, or why there is none: the screen
    /// shows it, a refusal is the footer notice.
    pub fn google_plan(
        &mut self,
        reply: Result<Box<crate::core::ai::mcp_catalog::connect::Preview>, String>,
    ) {
        self.connectors.google_plan(reply);
        if let Some(notice) = self.connectors.take_notice() {
            self.notice = Some(notice.into_owned());
        }
    }

    /// What became of Connect Google's write: its notice, and the files read
    /// again when something was written.
    pub fn google_connected(&mut self, done: crate::core::config_append::Connected) -> MenuCommand {
        let reload = self.connectors.google_connected(&done);
        self.notice = Some(done.notice().to_owned());
        if reload {
            MenuCommand::LoadPresence
        } else {
            MenuCommand::None
        }
    }

    /// What the write of an approval level answered: the notice either way,
    /// and the files read again so the screen and the restart line follow the
    /// disk (a refusal such as `changed on disk` shows the new state).
    pub fn approval_reply(&mut self, reply: Result<String, String>) -> MenuCommand {
        self.notice = Some(reply.unwrap_or_else(|notice| notice));
        MenuCommand::LoadPresence
    }

    /// This menu started a link session that has not ended.
    pub fn link_running(&self) -> bool {
        self.connectors.link_running()
    }

    /// The link session moved on.
    pub fn link_step(&mut self, step: crate::core::ai::mcp_catalog::link::Step) -> MenuCommand {
        match self.connectors.link_step(step) {
            connectors::Moved::Nothing => MenuCommand::None,
            connectors::Moved::Open(url) => self.open_or_copy(url),
            connectors::Moved::Said(result) => self.backup_reply(result),
        }
    }

    /// A probe ended.
    pub fn probe_reply(&mut self, report: Probed) {
        self.connectors.probe_reply(report);
    }

    /// The columns of text a row of the area can show: the popup is at most
    /// `WANT_WIDTH_AI` wide, less two borders and the space a row starts with.
    fn connectors_room(&self) -> usize {
        let cols = self.term.map_or(WANT_WIDTH_AI, |(cols, _)| cols);
        usize::from(cols.min(WANT_WIDTH_AI)).saturating_sub(3)
    }

    fn on_connectors_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Connectors))
    }

    /// Keys in the Connectors area. A repeat only scrolls and moves, except
    /// in an open field: a doubled letter there is text.
    fn on_connectors_key(&mut self, key: &KeyEvent, repeat: bool, config: &Config) -> MenuCommand {
        let moves = matches!(
            key.code,
            KeyCode::Char('j' | 'k') | KeyCode::Up | KeyCode::Down
        );
        if repeat && !moves && !self.connectors.field_open() {
            return MenuCommand::None;
        }
        let dirty = !self.edits(config).is_empty();
        let command = self.connectors.key(key, dirty, self.connectors_room());
        if let Some(notice) = self.connectors.take_notice() {
            self.notice = Some(notice.into_owned());
        }
        match command {
            MenuCommand::Open(url) => self.open_or_copy(url),
            other => other,
        }
    }

    /// The cores and memory the `Build jobs` row shows `auto` for and steps
    /// up to.
    pub fn with_build_machine(mut self, machine: build_jobs::Machine) -> Self {
        self.build_machine = machine;
        self
    }

    /// Whether commands can run on this system: without the Linux sandbox the
    /// Exec row says so.
    pub fn with_sandbox(mut self, sandbox: bool) -> Self {
        self.no_sandbox = !sandbox;
        self
    }

    /// Whether the host has a program that opens links in the browser:
    /// Ctrl+O then opens a link, else it copies it.
    pub fn with_opener(mut self, opener: bool) -> Self {
        self.opener = opener;
        self
    }

    /// The browser did not open the last link: the Feedback view says it
    /// was copied instead (the app copies it), and later links are copied.
    pub fn open_failed(&mut self) {
        self.opener = false;
        self.feedback_done = match self.feedback_done.take() {
            Some(Done::Opened) => Some(Done::Copied),
            Some(Done::NoGhOpened) => Some(Done::NoGhCopied),
            done => done,
        };
    }

    /// `url` opened when the host can, else copied.
    fn open_or_copy(&self, url: String) -> MenuCommand {
        if self.opener {
            MenuCommand::Open(url)
        } else {
            MenuCommand::Copy(url)
        }
    }

    /// What the Feedback form attaches: the host and the detected engines.
    pub fn with_feedback(mut self, facts: feedback::Facts) -> Self {
        self.facts = facts;
        self
    }

    /// Whether the selection is on the `Feedback` row.
    fn on_feedback_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Feedback))
    }

    /// Opens the Feedback form with `text` written in it (`/feedback` in a
    /// chat). Its row is selected first, so the form closes back to it.
    pub fn open_feedback(&mut self, text: &str) {
        self.show_feedback(feedback::Feedback::prefilled(self.facts.clone(), text));
    }

    /// Moves to the `Feedback` row and shows `form`.
    fn show_feedback(&mut self, form: feedback::Feedback) {
        let is_row = |item: &Item| matches!(item.kind, ItemKind::Feedback);
        let tab = table().iter().position(|tab| {
            let mut items = tab.sections.iter().flat_map(|section| section.items.iter());
            items.any(is_row)
        });
        if let Some(tab) = tab {
            self.go_to_tab(tab);
            self.selected = self.tab_items().position(is_row);
        }
        self.feedback = Some(form);
    }

    /// The model's draft accepted by the user: the form opens on its kind and
    /// fills its two fields, with the `Feedback` row selected. Nothing leaves
    /// before the Ctrl+S of the form.
    pub fn open_feedback_draft(&mut self, kind: feedback::Kind, title: &str, description: &str) {
        let form = feedback::Feedback::drafted(self.facts.clone(), kind, title, description);
        self.show_feedback(form);
    }

    /// The Feedback form while its fields are shown.
    pub fn feedback_form(&self) -> Option<&feedback::Feedback> {
        self.feedback.as_ref()
    }

    /// Whether the Feedback form, or what became of it, is shown.
    pub fn feedback_open(&self) -> bool {
        self.feedback.is_some() || self.feedback_done.is_some()
    }

    /// The Feedback view that replaces the rows while it is open.
    fn feedback_rows(&self) -> Option<Vec<Row>> {
        let owned = |lines: &[&str]| lines.iter().map(|l| (*l).to_owned()).collect();
        let lines = match &self.feedback_done {
            Some(Done::Copied) => owned(&feedback::COPIED),
            Some(Done::Opened) => owned(&feedback::OPENED),
            Some(Done::NoGhOpened) => owned(&feedback::NO_GH_OPENED),
            Some(Done::NoGhCopied) => owned(&feedback::NO_GH_COPIED),
            Some(Done::Sent(url)) => vec![feedback::SENT.to_owned(), url.clone()],
            Some(Done::Commented(url)) => vec![feedback::COMMENTED.to_owned(), url.clone()],
            None => self.feedback.as_ref()?.lines(),
        };
        let mut rows = vec![Row::Title(Cow::Borrowed("Feedback"))];
        rows.extend(lines.into_iter().map(|line| Row::Text(Cow::Owned(line))));
        Some(rows)
    }

    /// Keys while the Feedback view is open: every one goes to the form;
    /// once it is done, only Esc (back to the row) does anything, and
    /// Ctrl+O on a sent issue opens its link.
    fn on_feedback_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        if let Some(done) = &self.feedback_done {
            if repeat {
                return MenuCommand::None;
            }
            if key.code == KeyCode::Esc {
                self.feedback_done = None;
            } else if let Done::Sent(url) | Done::Commented(url) = done
                && key.code == KeyCode::Char('o')
                && key.modifiers == KeyModifiers::CONTROL
            {
                return self.open_or_copy(url.clone());
            }
            return MenuCommand::None;
        }
        let Some(form) = &mut self.feedback else {
            return MenuCommand::None;
        };
        match form.on_key(key, repeat) {
            feedback::Outcome::Handled => MenuCommand::None,
            feedback::Outcome::Close => {
                self.feedback = None;
                MenuCommand::None
            }
            feedback::Outcome::Send(request) => MenuCommand::SendIssue(Box::new(request)),
            feedback::Outcome::Open(link) => {
                self.feedback = None;
                let command = self.open_or_copy(link);
                self.feedback_done = Some(match command {
                    MenuCommand::Open(_) => Done::Opened,
                    _ => Done::Copied,
                });
                command
            }
        }
    }

    /// What became of the Feedback issue being sent. A sent issue, or a
    /// report added to an existing one, shows its link; similar issues are
    /// listed in the form; a failure keeps the form with the message; without
    /// `gh` the prefilled page opens instead (copied with no opener). An
    /// answer no form waits for changes nothing.
    pub fn feedback_reply(&mut self, reply: feedback::SendReply) -> MenuCommand {
        let Some(form) = self.feedback.as_mut().filter(|form| form.sending()) else {
            return MenuCommand::None;
        };
        match reply {
            feedback::SendReply::Sent(url) => {
                self.feedback = None;
                self.feedback_done = Some(Done::Sent(url));
                MenuCommand::None
            }
            feedback::SendReply::Commented(url) => {
                self.feedback = None;
                self.feedback_done = Some(Done::Commented(url));
                MenuCommand::None
            }
            feedback::SendReply::Similar(issues) => {
                form.found(issues);
                MenuCommand::None
            }
            feedback::SendReply::Failed(message) => {
                form.failed(&message);
                MenuCommand::None
            }
            feedback::SendReply::NoGh => {
                let Some(link) = form.fallback() else {
                    return MenuCommand::None;
                };
                self.feedback = None;
                let command = self.open_or_copy(link);
                self.feedback_done = Some(match command {
                    MenuCommand::Open(_) => Done::NoGhOpened,
                    _ => Done::NoGhCopied,
                });
                command
            }
        }
    }

    /// What the runtime found of the Hugging Face tokens when the menu
    /// opened, and the account known from earlier in this session.
    pub fn with_hf(mut self, facts: TokenFacts, name: Option<String>) -> Self {
        self.account = account::Account::new(facts, name);
        self
    }

    /// What the runtime found for an account request of the `Hugging Face`
    /// row; a failure it waited for becomes the footer error.
    pub fn account_reply(&mut self, reply: AccountReply) {
        let free = matches!(self.sub_view(), None | Some(SubView::AccountField));
        if let Some(message) = self.account.reply(reply, free) {
            self.error = Some(message);
        }
    }

    /// Whether the selection is on the `Hugging Face` row.
    fn on_account_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::HfAccount))
    }

    /// The token field that replaces the rows while it is open: the token
    /// drawn as one `•` per character, never as typed, and the link to
    /// create one.
    fn account_rows(&self) -> Option<Vec<Row>> {
        let field = self.account.field()?;
        Some(vec![
            Row::Title(Cow::Borrowed(account::TOKEN_TITLE)),
            Row::Field(field),
            Row::Text(Cow::Borrowed(account::TOKEN_HINT)),
            Row::Text(Cow::Borrowed(account::TOKEN_URL_HINT)),
            Row::Text(Cow::Borrowed(account::TOKEN_URL)),
        ])
    }

    /// Keys while the token field is open: every letter is typed, Ctrl+U
    /// clears, Ctrl+O opens the link to create a token, Enter checks the
    /// token and Esc goes back to the row (also while the check runs, which
    /// it stops).
    fn on_account_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        match key.code {
            KeyCode::Esc if !repeat => {
                if let Some(ask) = self.account.close() {
                    return MenuCommand::HfAccount(ask);
                }
            }
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => self.account.clear(),
            KeyCode::Char('o') if key.modifiers == KeyModifiers::CONTROL => {
                if !repeat {
                    return self.open_or_copy(account::TOKEN_URL.to_owned());
                }
            }
            _ if !plain => {}
            KeyCode::Char(c) => self.account.type_char(c),
            KeyCode::Backspace => self.account.backspace(),
            KeyCode::Enter if !repeat => {
                if let Some(ask) = self.account.submit() {
                    return MenuCommand::HfAccount(ask);
                }
            }
            _ => {}
        }
        MenuCommand::None
    }

    /// Keys while `disconnect <name>? (y/n)` waits: only a plain `y`
    /// disconnects, any other key keeps the token.
    fn on_account_prompt_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        if repeat {
            return MenuCommand::None;
        }
        let yes = key.code == KeyCode::Char('y') && key.modifiers.is_empty();
        self.account
            .answer(yes)
            .map_or(MenuCommand::None, MenuCommand::HfAccount)
    }

    /// Tells the menu a version was installed in this run, if any.
    pub fn with_installed(mut self, installed: Option<String>) -> Self {
        self.installed = installed;
        self
    }

    /// An install finished while the menu is open.
    pub fn set_installed(&mut self, installed: Option<String>) {
        self.installed = installed;
    }

    /// Puts the install command on the footer: Enter or `y` copies it. `why`
    /// is the reason the install did not run.
    pub fn show_update_command(&mut self, why: crate::core::update::Fallback) {
        self.command_shown = Some(why);
    }

    /// Whether the selection is on the Updates row.
    fn on_updates_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Updates))
    }

    /// Tells the menu which version is running (tests; the binary's own
    /// version is the default).
    #[cfg(test)]
    pub fn with_current(mut self, current: &str) -> Self {
        self.current = current.to_owned();
        self
    }

    /// Tells the menu which newer version is known, if any.
    pub fn with_update(mut self, update: Option<String>) -> Self {
        self.update = update;
        self
    }

    /// A late result of the update check, while the menu is open. It also
    /// ends a check asked with `r`.
    pub fn set_update(&mut self, update: Option<String>) {
        self.update = update;
        self.checking_update = false;
    }

    /// Whether `r` may ask for a check: update checks are on and nothing was
    /// installed in this run (the running binary is already the old one).
    fn can_check_update(&self) -> bool {
        self.original.update_check && !self.local_only_saved() && self.installed.is_none()
    }

    /// Whether local-only mode is on in the saved config: it alone gates the
    /// actual action of `r`.
    fn local_only_saved(&self) -> bool {
        self.ai
            .as_ref()
            .is_some_and(|ai| ai.original().local_only())
    }

    /// Whether local-only mode is on in the draft: the display and the
    /// notices follow it, like the task rows.
    fn local_only(&self) -> bool {
        self.ai.as_ref().is_some_and(|ai| ai.draft().local_only())
    }

    /// `r` on the Updates row: one check at a time.
    fn check_update(&mut self, repeat: bool) -> MenuCommand {
        if repeat || self.checking_update || !self.can_check_update() {
            // Never silent: say why no check starts.
            if !repeat && !self.checking_update && self.installed.is_none() {
                let why = if !self.original.update_check {
                    CHECK_OFF
                } else if self.local_only() {
                    UPDATES_OFF
                } else {
                    UPDATES_OFF_UNTIL_SAVE
                };
                self.notice = Some(why.to_owned());
            }
            return MenuCommand::None;
        }
        self.checking_update = true;
        MenuCommand::CheckUpdate
    }

    /// The lines of the update note, shown on the tab that has the note
    /// (Settings). Plain text: it is not a row, takes no key and runs
    /// nothing. Hidden on the other tabs and over the warning and the
    /// pickers, which have their own full-height views.
    pub fn update_note(&self) -> Option<[String; NOTE_ROWS]> {
        let latest = self.update.as_deref()?;
        let on_note_tab = table().get(self.tab).is_some_and(|tab| tab.note);
        (on_note_tab && !self.in_sub_level()).then(|| match self.command_shown {
            Some(why) => crate::core::update::fallback_lines(why),
            None => crate::core::update::menu_lines(latest),
        })
    }

    /// The one-line caution of the selected row, for the family switches that
    /// can change files or run code. Plain text: it takes no key.
    pub fn caution(&self) -> Option<&'static str> {
        if self.in_sub_level() {
            return None;
        }
        match self.selected_kind()? {
            ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(flag),
                ..
            }) if flag.table == TOOLS_TABLE && flag.key == "git_write" => Some(GIT_WRITE_HINT),
            ItemKind::Draft(choice) if choice.caution => Some(CAUTION),
            ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(flag),
                ..
            }) if flag.key == "github" => Some(GITHUB_HINT),
            ItemKind::Draft(AiChoice {
                value: DraftValue::Flag(flag),
                ..
            }) if flag.table == TOOLS_TABLE && flag.key == "git" => Some(GIT_HINT),
            ItemKind::Draft(AiChoice {
                value: DraftValue::List(list),
                ..
            }) if list.table == TOOLS_TABLE && list.key == "approval" => Some(APPROVAL_HINT),
            _ => None,
        }
    }

    /// The terminal size, given by the app before each key so the menu knows
    /// whether the popup (or only its one-line fallback) is on screen.
    pub fn set_term(&mut self, cols: u16, rows: u16) {
        self.term = Some((cols, rows));
    }

    /// Where the popup of the current view is drawn on `screen`, or `None`
    /// on the one-line fallback.
    pub fn popup_layout(&self, config: &Config, screen: Rect) -> Option<PopupLayout> {
        let tabbed = self.tab_labels().len() > 1;
        let note = self.update_note().map_or(0, |lines| lines.len());
        popup_layout(screen, self.rows(config).len(), tabbed, self.has_ai(), note)
    }

    /// A left click on the screen cell `(column, row)` of the size given by
    /// [`Self::set_term`]: on the link line of the token field, or of a
    /// sent Feedback issue, it does what Ctrl+O does; anywhere else, or on
    /// the one-line fallback, nothing.
    pub fn on_click(&self, config: &Config, column: u16, row: u16) -> MenuCommand {
        let Some((width, height)) = self.term else {
            return MenuCommand::None;
        };
        let screen = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let Some(layout) = self.popup_layout(config, screen) else {
            return MenuCommand::None;
        };
        let inner = layout.inner;
        let inside = (inner.x..inner.x + inner.width).contains(&column)
            && (layout.first_row..inner.y + inner.height).contains(&row);
        if !inside {
            return MenuCommand::None;
        }
        let index = usize::from(row - layout.first_row);
        match self.link_at(config, index) {
            Some(url) => self.open_or_copy(url),
            None => MenuCommand::None,
        }
    }

    /// The link drawn on body row `index`, if that row is one: the token
    /// field's link to create a token, or a sent Feedback issue's link.
    fn link_at(&self, config: &Config, index: usize) -> Option<String> {
        let link = match (self.sub_view(), &self.feedback_done) {
            (Some(SubView::AccountField), _) => account::TOKEN_URL,
            (Some(SubView::Feedback), Some(Done::Sent(url) | Done::Commented(url))) => url,
            _ => return None,
        };
        let on_link = matches!(
            self.rows(config).get(index),
            Some(Row::Text(text)) if text == link
        );
        on_link.then(|| link.to_owned())
    }

    /// Whether the privacy warning is readable in full: the popup fits the
    /// terminal. An unknown size counts as fitting.
    pub fn fits_warning(&self) -> bool {
        self.term
            .is_none_or(|(cols, rows)| cols >= WARNING_WIDTH && fits_size(cols, rows, MENU_BODY))
    }

    /// The download that runs when the menu opens.
    pub fn with_download(mut self, download: Option<Running>) -> Self {
        self.set_download(download);
        self
    }

    /// The download that runs, `None` once it ended.
    pub fn set_download(&mut self, download: Option<Running>) {
        if let Some(ai) = &mut self.ai {
            ai.set_download(download);
        }
    }

    /// A reply of the Hub. The picker keeps it only while it waits for that
    /// request; a failure it waited for becomes the footer error.
    pub fn hub_reply(&mut self, ask: Ask, answer: Result<Answer, String>) {
        let error = self.ai.as_mut().and_then(|ai| ai.hub_reply(&ask, answer));
        if let Some(message) = error {
            self.error = Some(message);
        }
    }

    /// A reply of the Ollama library. The picker keeps it only while it
    /// waits for that request; a failure it waited for becomes the footer
    /// error.
    pub fn ollama_reply(
        &mut self,
        ask: ollama_lib::Ask,
        answer: Result<ollama_lib::Answer, String>,
    ) {
        let error = self
            .ai
            .as_mut()
            .and_then(|ai| ai.ollama_reply(&ask, answer));
        if let Some(message) = error {
            self.error = Some(message);
        }
    }

    /// The result of install request `id`. The wizard keeps it only while it
    /// waits for that request.
    pub fn install_reply(&mut self, id: u64, answer: Result<InstallReply, String>) {
        if let Some(ai) = &mut self.ai {
            ai.install_reply(id, answer);
        }
    }

    /// The bytes on disk of the install download of request `id`.
    pub fn install_progress(&mut self, id: u64, done: u64) {
        if let Some(ai) = &mut self.ai {
            ai.install_progress(id, done);
        }
    }

    /// Whether the open install wizard waits on a download, which closing
    /// the menu must stop.
    pub fn install_downloading(&self) -> bool {
        self.ai.as_ref().is_some_and(AiMenu::install_downloading)
    }

    /// The request the open install wizard waits on. Tests only.
    #[cfg(test)]
    pub fn install_asking(&self) -> Option<crate::core::ai::picker::InstallAsk> {
        self.ai
            .as_ref()
            .and_then(AiMenu::picker)
            .and_then(|p| p.install())
            .and_then(|w| w.asking())
    }

    /// The chat turns running now, for the delete checks of the picker.
    pub fn set_turns(&mut self, turns: Vec<(String, String)>) {
        if let Some(ai) = &mut self.ai {
            ai.set_turns(turns);
        }
    }

    /// The result of delete request `id`. A picker that no longer waits for
    /// it keeps what it shows.
    pub fn delete_reply(&mut self, id: u64) {
        if let Some(ai) = &mut self.ai {
            ai.delete_reply(id);
        }
    }

    /// The runtime's measure of the file the Delete screen names: the size
    /// shows, or the screen closes and says why the file cannot go. A
    /// measure the screen no longer waits for changes nothing.
    pub fn delete_measured(&mut self, ask: DeleteAsk, answer: Result<(), String>) {
        let Some(ai) = &mut self.ai else {
            return;
        };
        if !ai.measures(ask.id) {
            return;
        }
        match answer {
            Ok(()) => ai.delete_measured(ask),
            Err(why) => {
                ai.delete_reply(ask.id);
                self.notice = Some(ask.target.failed(&why));
            }
        }
    }

    /// A frame drew the wizard: its prompts now accept `y`/`n`.
    pub fn install_arm(&mut self) {
        if let Some(ai) = &mut self.ai {
            ai.install_arm();
        }
    }

    /// Opens the install wizard over the open picker. Tests only.
    #[cfg(test)]
    pub fn open_install_for_test(&mut self, variants: Vec<crate::core::ai::install::Variant>) {
        if let Some(ai) = &mut self.ai {
            ai.open_install(variants);
        }
    }

    /// Whether the install wizard is open. Tests only.
    #[cfg(test)]
    pub fn install_open(&self) -> bool {
        self.ai
            .as_ref()
            .and_then(AiMenu::picker)
            .is_some_and(|p| p.install().is_some())
    }

    /// Adds the AI section, editing a draft of `ai` against `engines`.
    pub fn with_ai(mut self, ai: AiConfig, engines: Option<Detection>) -> Self {
        self.ai = Some(AiMenu::new(ai, engines));
        self
    }

    /// Tells the menu that the focused chat is local only by a project rule
    /// alone: the task rows its rule refuses are marked `off in this project`.
    pub fn with_project_local(mut self, on: bool) -> Self {
        self.set_project_local(on);
        self
    }

    /// `with_project_local` on an open menu: the focused chat changed.
    pub fn set_project_local(&mut self, on: bool) {
        if let Some(ai) = &mut self.ai {
            ai.set_project_local(on);
        }
    }

    /// Tells the menu the git project of the focused chat (`None` for a shell
    /// pane, a chat with no folder or one outside git): the `This project` row.
    pub fn with_project(mut self, project: Option<ProjectFacts>) -> Self {
        self.set_project(project);
        self
    }

    /// `with_project` on an open menu: the focused chat changed.
    pub fn set_project(&mut self, project: Option<ProjectFacts>) {
        if let Some(ai) = &mut self.ai {
            ai.set_project(project);
        }
    }

    /// Marks a detection run as in flight (the `refreshing…` cue).
    pub fn set_checking(&mut self, on: bool) {
        self.checking = on;
    }

    /// Replaces the detection in place; selection and draft stay.
    pub fn set_engines(&mut self, engines: Option<Detection>) {
        self.checking = false;
        if let Some(ai) = &mut self.ai {
            ai.set_engines(engines);
        }
    }

    /// The AI choice being edited (unset without an AI section).
    pub fn ai_draft(&self) -> AiConfig {
        self.ai
            .as_ref()
            .map(|ai| ai.draft().clone())
            .unwrap_or_default()
    }

    /// The tabs this menu shows, in table order: the ones that pass
    /// [`tab_shown`].
    pub fn tabs(&self) -> impl Iterator<Item = &'static Tab> + use<> {
        let has_ai = self.ai.is_some();
        table().iter().filter(move |tab| tab_shown(tab, has_ai))
    }

    /// The labels of the tab bar. The tab with the update note wears a `*`
    /// while an update waits, like the `* Updates` row.
    pub fn tab_labels(&self) -> Vec<String> {
        let waiting = self.update.is_some() && self.installed.is_none();
        self.tabs()
            .map(|tab| {
                if tab.note && waiting {
                    format!("{}*", tab.label)
                } else {
                    tab.label.to_owned()
                }
            })
            .collect()
    }

    /// The index of the active tab among [`MenuState::tabs`] (its place in
    /// the bar, which is not its place in [`TABS`] while a tab is hidden).
    pub fn active_tab(&self) -> usize {
        let has_ai = self.ai.is_some();
        table()
            .iter()
            .take(self.tab)
            .filter(|tab| tab_shown(tab, has_ai))
            .count()
    }

    /// Whether the menu is in a view that replaces the rows: the privacy
    /// warning, a picker level or the custom field. The tab keys are inert
    /// there.
    pub fn in_sub_level(&self) -> bool {
        match self.sub_view() {
            Some(
                SubView::Warning
                | SubView::Picker
                | SubView::AccountField
                | SubView::Feedback
                | SubView::Usage
                | SubView::Connectors,
            ) => true,
            None => false,
        }
    }

    /// Whether something the user is answering or editing is up: a view that
    /// replaces the rows (the warning, a picker level with its delete
    /// confirmation, the token field, the Feedback form, the usage view) or
    /// the Hugging Face `y/n` footer. Moving the selection under it would
    /// change what its answer applies to, so a drafted issue does not open.
    pub fn holds_a_view(&self) -> bool {
        self.in_sub_level() || self.account.prompt().is_some()
    }

    /// Whether the menu has an AI section.
    pub fn has_ai(&self) -> bool {
        self.ai.is_some()
    }

    /// The rows of the active tab, in table order. The chat bell rows edit
    /// the AI draft, so a menu without an AI section has none of them.
    fn tab_items(&self) -> impl Iterator<Item = &'static Item> + use<> {
        let has_ai = self.ai.is_some();
        table()
            .get(self.tab)
            .into_iter()
            .flat_map(|tab| tab.sections.iter())
            .flat_map(|section| section.items.iter())
            .filter(move |item| row_shown(item, has_ai))
    }

    /// The descriptor kind under the selection, in the active tab. Rows are
    /// found by kind, never by a position in a table, so a row can be added
    /// there without touching the key handling.
    fn selected_kind(&self) -> Option<&'static ItemKind> {
        self.tab_items().nth(self.selected?).map(|item| &item.kind)
    }

    /// Whether the selection is on an AI task row (the ones with a picker).
    pub fn on_ai_row(&self) -> bool {
        matches!(
            self.selected_kind(),
            Some(ItemKind::Assign(_) | ItemKind::AssignRoles)
        )
    }

    /// Whether the selection is on a row of the AI draft that is not a
    /// task: `Profile`, `Context`, `Memory`, `Notify`, `Tools`, a family switch
    /// or `Approval`.
    fn on_draft_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Draft(_)))
    }

    /// Whether the selection is on the Notify or the Sound row.
    fn on_notify_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Draft(choice)) if choice.test)
    }

    fn test_notify(&self) -> MenuCommand {
        match &self.ai {
            Some(ai) => MenuCommand::TestNotify {
                mode: ai.draft().notify(),
                sound: ai.draft().notify_sound(),
            },
            None => MenuCommand::None,
        }
    }

    /// The view that is open over the rows. The views are not always exclusive
    /// (a late Hugging Face reply could open the token field over another
    /// view), so the order below is the priority, and the late reply waits
    /// instead of opening the field.
    fn sub_view(&self) -> Option<SubView> {
        if self.in_warning() {
            Some(SubView::Warning)
        } else if self.ai.as_ref().is_some_and(|ai| ai.picker().is_some()) {
            Some(SubView::Picker)
        } else if self.account.field().is_some() {
            Some(SubView::AccountField)
        } else if self.feedback_open() {
            Some(SubView::Feedback)
        } else if self.usage.is_some() {
            Some(SubView::Usage)
        } else if self.connectors.is_open() {
            Some(SubView::Connectors)
        } else {
            None
        }
    }

    /// Whether the privacy warning is shown over the menu.
    pub fn in_warning(&self) -> bool {
        self.ai.as_ref().is_some_and(AiMenu::warning)
    }

    /// The privacy warning that replaces the rows while it is open.
    fn warning_rows() -> Vec<Row> {
        let mut rows = vec![Row::Title(Cow::Borrowed(
            "Memory: save and copy notes to engram",
        ))];
        rows.extend(WARNING_TEXT.iter().map(|l| Row::Text(Cow::Borrowed(*l))));
        rows.push(Row::Text(Cow::Borrowed("")));
        rows.push(Row::Title(Cow::Borrowed(WARNING_PROMPT)));
        rows
    }

    /// Keys while the warning is open: only an unmodified lowercase `y`
    /// accepts, everything else declines, and Esc never leaves the menu.
    /// When the popup does not fit the facts are hidden behind the one-line
    /// fallback, so nothing accepts then (informed consent). Repeat events
    /// are ignored.
    fn on_warning_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        if repeat {
            return MenuCommand::None;
        }
        let accept =
            self.fits_warning() && key.code == KeyCode::Char('y') && key.modifiers.is_empty();
        let choice = match self.selected_kind() {
            Some(ItemKind::Draft(choice)) => Some(choice),
            _ => None,
        };
        if let Some(ai) = &mut self.ai {
            ai.answer_warning(accept, choice);
        }
        MenuCommand::None
    }

    /// Selectable rows: those of the active tab.
    fn selectable(&self) -> usize {
        self.tab_items().count()
    }

    /// The picker view: a title and the window of rows around the cursor.
    fn picker_rows(&self) -> Option<Vec<Row>> {
        let ai = self.ai.as_ref()?;
        let picker = ai.picker()?;
        let all = ai.pick_rows();
        let row = match picker.target {
            Target::All => "Set all tasks",
            Target::Task(task) => task.id(),
            Target::Roles => "Set all ODD + RDD roles",
        };
        let mut title = match &picker.level {
            Level::Engines => format!("Engine for {row}"),
            Level::Models { engine } | Level::Custom { engine, .. } => {
                format!("Model for {row} ({engine})")
            }
            Level::Hub(hub) => hub.title(),
            Level::Ollama(ollama) => ollama.title(),
            Level::Install(wizard) => wizard.title(),
            Level::Delete(delete) => delete.title(),
        };
        if let Some(counter) = picker.counter(all.len()) {
            title = format!("{title} {counter}");
        }
        let mut rows = vec![Row::Title(Cow::Owned(title))];
        if let Some(text) = picker.text() {
            rows.push(Row::Field(text.to_owned()));
            return Some(rows);
        }
        if let Some(text) = picker.hub().and_then(|hub| hub.text()) {
            rows.push(Row::Field(text.to_owned()));
            rows.push(Row::Text(Cow::Borrowed(QUERY_HINT)));
            return Some(rows);
        }
        for index in picker.visible(all.len()) {
            let pick = &all[index];
            rows.push(Row::Pick {
                label: pick.label.clone(),
                mark: pick.mark.clone(),
                selected: index == picker.cursor(),
                enabled: pick.enabled,
                current: pick.current,
                tools: pick.tools,
            });
        }
        Some(rows)
    }

    /// The target of the selected AI row.
    fn selected_target(&self) -> Option<Target> {
        match self.selected_kind()? {
            ItemKind::Assign(None) => Some(Target::All),
            ItemKind::Assign(Some(task)) => Some(Target::Task(*task)),
            ItemKind::AssignRoles => Some(Target::Roles),
            ItemKind::Choice(_)
            | ItemKind::Toggle(_)
            | ItemKind::Draft(_)
            | ItemKind::Updates
            | ItemKind::HfAccount
            | ItemKind::Feedback
            | ItemKind::Usage
            | ItemKind::Connectors
            | ItemKind::Project
            | ItemKind::Jobs => None,
        }
    }

    /// The Updates row: the running version, and the newer one when known.
    /// The name carries a `*` while an update is waiting.
    fn updates_row(&self, selected: bool) -> Row {
        let (label, value) = match (&self.installed, &self.update) {
            (Some(done), _) => ("Updates", crate::core::update::installed_value(done)),
            (None, Some(_)) if self.checking_update => ("* Updates", "checking…".to_owned()),
            (None, Some(latest)) => ("* Updates", format!("{latest} available")),
            (None, None) if self.checking_update => ("Updates", "checking…".to_owned()),
            (None, None) => ("Updates", self.current.clone()),
        };
        let value = if self.local_only() && self.original.update_check {
            format!("{value}{UPDATES_OFF_SUFFIX}")
        } else {
            value
        };
        Row::Item {
            label,
            value: Some(Cow::Owned(value)),
            selected,
            enabled: true,
        }
    }

    pub fn rows(&self, config: &Config) -> Vec<Row> {
        match self.view_rows() {
            Some(rows) => rows,
            None => scrolled(self.tab_rows(config)),
        }
    }

    /// The rows of the view open over the tabs, when one is.
    fn view_rows(&self) -> Option<Vec<Row>> {
        match self.sub_view() {
            Some(SubView::Warning) => Some(Self::warning_rows()),
            Some(SubView::Picker) => self.picker_rows(),
            Some(SubView::AccountField) => self.account_rows(),
            Some(SubView::Feedback) => self.feedback_rows(),
            Some(SubView::Usage) => self.usage_rows(),
            Some(SubView::Connectors) => Some(self.connectors.rows(self.connectors_room())),
            None => None,
        }
    }

    /// Every row of the active tab, before [`scrolled`] cuts it to the popup.
    pub(crate) fn tab_rows(&self, config: &Config) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut index = 0;
        // With tabs the bar names the section; a title only stays when the
        // menu has a single tab (no bar is drawn then).
        let titled = self.tabs().count() == 1;
        let sections = table().get(self.tab).map_or(&[][..], |tab| tab.sections);
        for (at, section) in sections.iter().enumerate() {
            // Past the first, a section of the tab keeps its title.
            if titled || at > 0 {
                rows.push(Row::Title(Cow::Borrowed(section.title)));
            }
            for item in section
                .items
                .iter()
                .filter(|item| self.ai.is_some() || !item.kind.needs_ai())
            {
                rows.push(match &item.kind {
                    ItemKind::Assign(_) | ItemKind::AssignRoles => {
                        let row = Row::Item {
                            label: item.label,
                            value: self.ai.as_ref().map(|ai| {
                                Cow::Owned(match &item.kind {
                                    ItemKind::Assign(task) => ai.value(*task),
                                    _ => ai.draft().roles_aggregate(),
                                })
                            }),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Draft(choice) => {
                        let row = Row::Item {
                            label: item.label,
                            value: self.ai.as_ref().map(|ai| {
                                let text = choice.shown(ai.draft());
                                let on = matches!(
                                    &choice.value,
                                    DraftValue::Flag(flag) if (flag.get)(ai.draft()) == 1
                                );
                                if self.local_only() && is_github_row(Some(&item.kind)) {
                                    return Cow::Borrowed("off: local only");
                                }
                                match choice.badge {
                                    Some(Badge::NeedsSandbox) if self.no_sandbox && on => {
                                        Cow::Borrowed("on · needs Linux sandbox")
                                    }
                                    _ => text,
                                }
                            }),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Project => {
                        let row = Row::Item {
                            label: item.label,
                            value: self.ai.as_ref().map(|ai| Cow::Owned(ai.project_value())),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Updates => {
                        let row = self.updates_row(self.selected == Some(index));
                        index += 1;
                        row
                    }
                    ItemKind::HfAccount => {
                        let row = Row::Item {
                            label: item.label,
                            value: Some(Cow::Owned(self.account.value())),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Usage => {
                        let row = Row::Item {
                            label: item.label,
                            value: self
                                .ai
                                .as_ref()
                                .map(|ai| Cow::Owned(usage_summary(ai.draft()))),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Feedback => {
                        let row = Row::Item {
                            label: item.label,
                            value: Some(Cow::Borrowed(FEEDBACK_VALUE)),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Connectors => {
                        let row = Row::Item {
                            label: item.label,
                            value: Some(self.connectors.value()),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Jobs => {
                        let row = Row::Item {
                            label: item.label,
                            value: Some(Cow::Owned(build_jobs::label(
                                config.build_jobs,
                                self.build_machine,
                            ))),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                    ItemKind::Choice(choice) | ItemKind::Toggle(choice) => {
                        let row = Row::Item {
                            label: item.label,
                            value: Some(Cow::Borrowed(choice.values[(choice.get)(config)])),
                            selected: self.selected == Some(index),
                            enabled: true,
                        };
                        index += 1;
                        row
                    }
                });
            }
        }
        rows
    }

    /// Interprets a key. Release is ignored; a repeat moves and cycles but
    /// never saves or cancels; a pending error is cleared by the next press.
    /// Ctrl+H is Backspace in every text field.
    pub fn on_key(&mut self, key: &KeyEvent, repeat: bool, config: &mut Config) -> MenuCommand {
        let command = self.handle_key(key, repeat, config);
        // A refused token waited for the view that was open to close.
        if self.sub_view().is_none() && self.account.open_pending() {
            self.notice = Some(NOTICE_TOKEN_REFUSED.to_owned());
        }
        command
    }

    fn handle_key(&mut self, key: &KeyEvent, repeat: bool, config: &mut Config) -> MenuCommand {
        let key = &crate::core::keys::backspace_alias(*key);
        if key.kind == KeyEventKind::Release {
            return MenuCommand::None;
        }
        if !repeat {
            self.error = None;
            self.notice = None;
            self.copied = None;
            self.test_report = None;
            // Enter and `y` on the row copy the shown command; any other
            // press hides it.
            let copies = self.command_shown.is_some()
                && self.on_updates_row()
                && matches!(key.code, KeyCode::Enter | KeyCode::Char('y'));
            if !copies {
                self.command_shown = None;
            }
        }
        let view = self.sub_view();
        if view == Some(SubView::Warning) {
            return self.on_warning_key(key, repeat);
        }
        if self.account.prompt().is_some() {
            return self.on_account_prompt_key(key, repeat);
        }
        match view {
            Some(SubView::AccountField) => return self.on_account_key(key, repeat),
            Some(SubView::Feedback) => return self.on_feedback_key(key, repeat),
            Some(SubView::Usage) => return self.on_usage_key(key, repeat),
            Some(SubView::Connectors) => return self.on_connectors_key(key, repeat, config),
            Some(SubView::Picker) => return self.on_picker_key(key, repeat),
            Some(SubView::Warning) | None => {}
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return MenuCommand::None;
        }
        match key.code {
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => self.step_tab(false),
            KeyCode::Tab => self.step_tab(true),
            KeyCode::BackTab => self.step_tab(false),
            KeyCode::Char(digit @ '0'..='9') if key.modifiers.is_empty() => self.jump_tab(digit),
            KeyCode::Char('j') | KeyCode::Down => self.step_selection(true),
            KeyCode::Char('k') | KeyCode::Up => self.step_selection(false),
            KeyCode::Enter | KeyCode::Char('l' | 'h' | ' ') | KeyCode::Right | KeyCode::Left
                if self.on_usage_row() =>
            {
                if !repeat {
                    self.usage = Some(0);
                }
                MenuCommand::None
            }
            KeyCode::Char('l' | ' ') | KeyCode::Right => self.cycle(true, config),
            KeyCode::Char('h') | KeyCode::Left => self.cycle(false, config),
            KeyCode::Char('s') if !repeat => MenuCommand::Save,
            KeyCode::Char('r') if self.on_updates_row() => self.check_update(repeat),
            KeyCode::Char('r') if !repeat && self.on_ai_row() => MenuCommand::Refresh,
            KeyCode::Char('t') if !repeat && self.on_notify_row() => self.test_notify(),
            KeyCode::Enter | KeyCode::Char('y') if !repeat && self.command_shown.is_some() => {
                MenuCommand::Copy(crate::core::update::INSTALL_COMMAND.to_owned())
            }
            KeyCode::Enter if self.on_updates_row() => {
                if !repeat && self.update.is_some() && self.installed.is_none() {
                    MenuCommand::Update
                } else {
                    MenuCommand::None
                }
            }
            KeyCode::Enter if !repeat && self.on_ai_row() => self.open_picker(),
            KeyCode::Char('d') if !repeat && self.on_account_row() => {
                self.account.forget();
                MenuCommand::None
            }
            KeyCode::Enter if self.on_connectors_row() => {
                if repeat {
                    MenuCommand::None
                } else {
                    self.connectors.open()
                }
            }
            KeyCode::Enter if self.on_feedback_row() => {
                if !repeat {
                    self.feedback = Some(feedback::Feedback::new(self.facts.clone()));
                }
                MenuCommand::None
            }
            KeyCode::Enter if self.on_account_row() => match self.account.enter() {
                Some(ask) if !repeat => MenuCommand::HfAccount(ask),
                _ => MenuCommand::None,
            },
            KeyCode::Enter
                if repeat
                    && (self.on_ai_row()
                        || self.on_draft_row()
                        || matches!(self.selected_kind(), Some(ItemKind::Project))) =>
            {
                MenuCommand::None
            }
            KeyCode::Enter => self.cycle(true, config),
            KeyCode::Esc if !repeat => MenuCommand::Cancel,
            _ => MenuCommand::None,
        }
    }

    /// Whether the selection is on the `Usage (alpha)` row.
    fn on_usage_row(&self) -> bool {
        matches!(self.selected_kind(), Some(ItemKind::Usage))
    }

    /// The usage view that replaces the rows while it is open.
    fn usage_rows(&self) -> Option<Vec<Row>> {
        let (cursor, ai) = (self.usage?, self.ai.as_ref()?);
        let mut rows = vec![Row::Title(Cow::Borrowed(USAGE_LABEL))];
        for (at, item) in USAGE_SECTION.items.iter().enumerate() {
            let ItemKind::Draft(choice) = &item.kind else {
                continue;
            };
            if let (Some(field), true) = (&self.limit_edit, at == cursor) {
                rows.push(Row::Edit {
                    label: item.label,
                    value: format!("{field}_"),
                    selected: true,
                });
                continue;
            }
            rows.push(Row::Item {
                label: item.label,
                value: Some(choice.shown(ai.draft())),
                selected: at == cursor,
                enabled: true,
            });
        }
        Some(rows)
    }

    /// Keys in the usage view: the rows cycle like any draft row, Esc goes
    /// back to Settings keeping the draft, and `s` saves as it does there.
    fn on_usage_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        if self.limit_edit.is_some() {
            self.on_limit_key(key, repeat);
            return MenuCommand::None;
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            self.notice = Some(NOTICE_USAGE_KEY.to_owned());
            return MenuCommand::None;
        }
        let Some(cursor) = self.usage else {
            return MenuCommand::None;
        };
        let count = USAGE_SECTION.items.len();
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.usage = Some((cursor + 1) % count),
            KeyCode::Char('k') | KeyCode::Up => self.usage = Some((cursor + count - 1) % count),
            KeyCode::Char('l' | ' ') | KeyCode::Right => self.step_usage(cursor, true),
            KeyCode::Char('h') | KeyCode::Left => self.step_usage(cursor, false),
            KeyCode::Enter if !repeat && self.limit_at(cursor).is_some() => {
                self.start_limit(cursor);
            }
            KeyCode::Enter if !repeat => self.step_usage(cursor, true),
            KeyCode::Char('s') if !repeat => return MenuCommand::Save,
            KeyCode::Esc if !repeat => self.usage = None,
            // A held key repeats without saying anything twice.
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('s') => {}
            _ => self.notice = Some(NOTICE_USAGE_KEY.to_owned()),
        }
        MenuCommand::None
    }

    fn step_usage(&mut self, cursor: usize, forward: bool) {
        if self.limit_at(cursor).is_some() {
            self.notice = Some(NOTICE_LIMIT_ENTER.to_owned());
            return;
        }
        if let (
            Some(ai),
            Some(Item {
                kind: ItemKind::Draft(choice),
                ..
            }),
        ) = (&mut self.ai, USAGE_SECTION.items.get(cursor))
        {
            ai.step_draft(choice, forward);
        }
    }

    fn open_picker(&mut self) -> MenuCommand {
        if let (Some(target), Some(ai)) = (self.selected_target(), &mut self.ai) {
            ai.open_picker(target);
        }
        MenuCommand::None
    }

    /// Keys while the picker is open: nothing reaches the task list, and Esc
    /// never cancels the menu.
    fn on_picker_key(&mut self, key: &KeyEvent, repeat: bool) -> MenuCommand {
        let Some(ai) = &mut self.ai else {
            return MenuCommand::None;
        };
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        if ai.picker().is_some_and(Picker::asks_cancel) {
            // Only a plain `y` cancels; any other key keeps the download.
            if repeat {
                return MenuCommand::None;
            }
            let yes = plain && key.code == KeyCode::Char('y');
            return match ai.drive(|p, _, _| p.answer_cancel(yes)) {
                Outcome::CancelDownload => MenuCommand::CancelDownload,
                _ => MenuCommand::None,
            };
        }
        if ai.picker().is_some_and(|p| p.hub().is_some()) {
            return Self::on_hub_key(ai, key, repeat);
        }
        if ai.picker().is_some_and(|p| p.ollama().is_some()) {
            return Self::on_ollama_key(ai, key, repeat);
        }
        if ai.picker().is_some_and(|p| p.install().is_some()) {
            return Self::on_install_key(ai, key, repeat);
        }
        if ai.picker().is_some_and(|p| p.delete().is_some()) {
            // Only a plain, new `y` deletes; any other key goes back.
            if repeat {
                return MenuCommand::None;
            }
            let yes = key.code == KeyCode::Char('y') && key.modifiers.is_empty();
            let outcome = ai.delete_answer(yes);
            return self.delete_outcome(outcome);
        }
        // The custom field is checked before the modifier guard: Ctrl+U
        // clears it, and every letter, shortcuts included, is typed.
        if ai.picker().is_some_and(|p| p.text().is_some()) {
            match key.code {
                KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                    ai.edit(Picker::clear_text);
                }
                _ if !plain => {}
                KeyCode::Char(c) => ai.edit(|p| p.type_char(c)),
                KeyCode::Backspace => ai.edit(Picker::backspace),
                KeyCode::Enter if !repeat => {
                    ai.drive(Picker::enter);
                }
                KeyCode::Esc if !repeat => {
                    ai.drive(Picker::back);
                }
                _ => {}
            }
            return MenuCommand::None;
        }
        if !plain {
            return MenuCommand::None;
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => ai.edit_with(|p, d, e| p.step(true, d, e)),
            KeyCode::Char('k') | KeyCode::Up => ai.edit_with(|p, d, e| p.step(false, d, e)),
            KeyCode::Enter if !repeat => match ai.drive(Picker::enter) {
                Outcome::Copy(text) => return MenuCommand::Copy(text),
                // The Hugging Face entry row asks for the popular models.
                Outcome::Ask(ask) => return MenuCommand::HubAsk(ask),
                // So does the Ollama entry row, from the Ollama library.
                Outcome::OllamaAsk(ask) => return MenuCommand::OllamaAsk(ask),
                // The other source downloads: one runs at a time.
                Outcome::Busy => self.error = Some(BUSY.to_owned()),
                // An owned install asks for the newer build check.
                Outcome::Install(ask) => return MenuCommand::Install(ask),
                _ => {}
            },
            KeyCode::Char('d') if !repeat => {
                let outcome = ai.open_delete();
                return self.delete_outcome(outcome);
            }
            KeyCode::Char('y') if !repeat => {
                if let Outcome::Copy(text) = ai.drive(|p, d, e| p.copy(d, e)) {
                    return MenuCommand::Copy(text);
                }
            }
            KeyCode::Esc if !repeat => {
                ai.drive(Picker::back);
            }
            KeyCode::Char('s') if !repeat => return MenuCommand::Save,
            KeyCode::Char('r')
                if !repeat && ai.drive(|p, _, _| p.refresh()) == Outcome::Refresh =>
            {
                return MenuCommand::Refresh;
            }
            _ => {}
        }
        MenuCommand::None
    }

    /// What a key on a model row or the Delete screen led to. A refused
    /// delete says why.
    fn delete_outcome(&mut self, outcome: Outcome) -> MenuCommand {
        match outcome {
            Outcome::Delete(ask) => return MenuCommand::DeleteModel(ask),
            Outcome::Measure(ask) => return MenuCommand::MeasureModel(ask),
            Outcome::Refused(why) => self.notice = Some(why),
            Outcome::Busy => self.error = Some(BUSY.to_owned()),
            _ => {}
        }
        MenuCommand::None
    }

    /// Keys on the install wizard. Esc goes back one screen (a download asks
    /// first); `y` and `n` answer the step a screen proposes; Enter chooses
    /// a build. No key here saves or edits the config.
    fn on_install_key(ai: &mut AiMenu, key: &KeyEvent, repeat: bool) -> MenuCommand {
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let outcome = match key.code {
            KeyCode::Esc if !repeat => ai.drive(Picker::back),
            _ if !plain => Outcome::Stay,
            KeyCode::Char('j') | KeyCode::Down => {
                ai.edit_with(|p, d, e| p.step(true, d, e));
                Outcome::Stay
            }
            KeyCode::Char('k') | KeyCode::Up => {
                ai.edit_with(|p, d, e| p.step(false, d, e));
                Outcome::Stay
            }
            _ if repeat => Outcome::Stay,
            KeyCode::Enter => ai.drive(Picker::enter),
            KeyCode::Char('y') => ai.drive(|p, d, e| p.install_answer(true, d, e)),
            KeyCode::Char('n') => ai.drive(|p, d, e| p.install_answer(false, d, e)),
            _ => Outcome::Stay,
        };
        match outcome {
            Outcome::Install(ask) => MenuCommand::Install(ask),
            Outcome::Copy(text) => MenuCommand::Copy(text),
            Outcome::Ask(ask) => MenuCommand::HubAsk(ask),
            _ => MenuCommand::None,
        }
    }

    /// Keys on the Hugging Face screens. Esc goes back one screen, also
    /// while a request runs; every other key waits for its reply. Only `y`
    /// on the Confirm screen downloads; no key here saves or edits the
    /// config.
    fn on_hub_key(ai: &mut AiMenu, key: &KeyEvent, repeat: bool) -> MenuCommand {
        let Some(hub) = ai.picker().and_then(Picker::hub) else {
            return MenuCommand::None;
        };
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        if key.code == KeyCode::Esc {
            if !repeat {
                ai.drive(Picker::back);
            }
            return MenuCommand::None;
        }
        if hub.asking().is_some() {
            return MenuCommand::None;
        }
        let outcome = match (hub.screen(), key.code) {
            (Screen::Query(_), KeyCode::Char('u')) if key.modifiers == KeyModifiers::CONTROL => {
                ai.edit(Picker::clear_text);
                Outcome::Stay
            }
            _ if !plain => Outcome::Stay,
            (Screen::Query(_), KeyCode::Char(c)) => {
                ai.edit(|p| p.type_char(c));
                Outcome::Stay
            }
            (Screen::Query(_), KeyCode::Backspace) => {
                ai.edit(Picker::backspace);
                Outcome::Stay
            }
            (Screen::Query(_), _) if key.code != KeyCode::Enter => Outcome::Stay,
            (_, KeyCode::Char('j') | KeyCode::Down) => {
                ai.edit_with(|p, d, e| p.step(true, d, e));
                Outcome::Stay
            }
            (_, KeyCode::Char('k') | KeyCode::Up) => {
                ai.edit_with(|p, d, e| p.step(false, d, e));
                Outcome::Stay
            }
            _ if repeat => Outcome::Stay,
            (_, KeyCode::Enter) => ai.drive(Picker::enter),
            (Screen::Confirm(_), KeyCode::Char('y')) => ai.drive(Picker::hub_download),
            (Screen::Confirm(_), KeyCode::Char('n')) => ai.drive(Picker::back),
            _ => Outcome::Stay,
        };
        match outcome {
            Outcome::Ask(ask) => MenuCommand::HubAsk(ask),
            Outcome::Download(job) => MenuCommand::Download(job),
            _ => MenuCommand::None,
        }
    }

    /// Keys on the Ollama screens. Esc stops waiting for a request, or goes
    /// back one screen; every other key waits for its reply. Only `y` on
    /// the Confirm screen pulls; no key here saves or edits the config.
    fn on_ollama_key(ai: &mut AiMenu, key: &KeyEvent, repeat: bool) -> MenuCommand {
        let Some(ollama) = ai.picker().and_then(Picker::ollama) else {
            return MenuCommand::None;
        };
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        if key.code == KeyCode::Esc {
            if !repeat {
                ai.drive(Picker::back);
            }
            return MenuCommand::None;
        }
        if ollama.asking().is_some() || !plain {
            return MenuCommand::None;
        }
        let confirm = matches!(ollama.screen(), Some(OllamaScreen::Confirm(_)));
        let outcome = match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                ai.edit_with(|p, d, e| p.step(true, d, e));
                Outcome::Stay
            }
            KeyCode::Char('k') | KeyCode::Up => {
                ai.edit_with(|p, d, e| p.step(false, d, e));
                Outcome::Stay
            }
            _ if repeat => Outcome::Stay,
            KeyCode::Enter => ai.drive(Picker::enter),
            KeyCode::Char('y') if confirm => ai.drive(Picker::ollama_pull),
            KeyCode::Char('n') if confirm => ai.drive(Picker::back),
            _ => Outcome::Stay,
        };
        match outcome {
            Outcome::OllamaAsk(ask) => MenuCommand::OllamaAsk(ask),
            Outcome::Pull(pull) => MenuCommand::Pull(pull),
            _ => MenuCommand::None,
        }
    }

    /// Moves to the next (or previous) visible tab, wrapping. Each tab
    /// remembers its own cursor. A single tab says so in the footer.
    fn step_tab(&mut self, forward: bool) -> MenuCommand {
        let has_ai = self.ai.is_some();
        let shown: Vec<usize> = (0..table().len())
            .filter(|&index| tab_shown(&table()[index], has_ai))
            .collect();
        if shown.len() < 2 {
            self.notice = Some(NOTICE_ONE_TAB.to_owned());
            return MenuCommand::None;
        }
        let at = shown.iter().position(|&index| index == self.tab);
        let target = match (at, forward) {
            (Some(at), true) => shown[(at + 1) % shown.len()],
            (Some(at), false) => shown[(at + shown.len() - 1) % shown.len()],
            (None, _) => shown[0],
        };
        self.go_to_tab(target)
    }

    /// The jump keys: `1` to `5` go to that place of [`TABS`], whatever is
    /// visible. A tab that is not there says why in the footer, and so does a
    /// digit outside the table.
    fn jump_tab(&mut self, digit: char) -> MenuCommand {
        let target = (digit as usize).wrapping_sub('1' as usize);
        let Some(tab) = table().get(target) else {
            self.notice = Some(NOTICE_RANGE.to_owned());
            return MenuCommand::None;
        };
        if target == self.tab {
            self.notice = Some(format!("Already on {}", tab.label));
            return MenuCommand::None;
        }
        let has_ai = self.ai.is_some();
        if !tab_shown(tab, has_ai) {
            self.notice = Some(if tab.needs_ai && !has_ai {
                NOTICE_NO_AI.to_owned()
            } else {
                format!("No {} yet", tab.label.to_lowercase())
            });
            return MenuCommand::None;
        }
        self.go_to_tab(target)
    }

    /// Leaves the active tab saving its cursor and loads the one of `target`.
    /// The active tab's cursor lives in `selected`.
    fn go_to_tab(&mut self, target: usize) -> MenuCommand {
        if let Some(selected) = self.selected {
            self.tab_cursor[self.tab] = selected;
        }
        self.tab = target;
        let rows = self.selectable();
        self.selected = (rows > 0).then(|| self.tab_cursor[self.tab].min(rows - 1));
        MenuCommand::None
    }

    fn step_selection(&mut self, forward: bool) -> MenuCommand {
        let count = self.selectable();
        debug_assert!(
            count > 0 || self.selected.is_none(),
            "selection without rows"
        );
        self.selected = self.selected.map(|index| {
            if forward {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }
        });
        MenuCommand::None
    }

    fn cycle(&mut self, forward: bool, config: &mut Config) -> MenuCommand {
        if self.selected.is_none() {
            return MenuCommand::None;
        }
        if self.on_draft_row() {
            // A draft row only changes the AI draft: no relayout and no other
            // effect until the save.
            let kind = self.selected_kind();
            if self.local_only() && is_github_row(kind) {
                self.notice = Some(crate::core::ai::config::GITHUB_OFF_LOCAL_ONLY.to_owned());
                return MenuCommand::None;
            }
            if let (Some(ai), Some(ItemKind::Draft(choice))) = (&mut self.ai, kind) {
                ai.step_draft(choice, forward);
            }
            return MenuCommand::None;
        }
        if let Some(ItemKind::Project) = self.selected_kind() {
            if !self.ai.as_mut().is_some_and(AiMenu::toggle_project) {
                self.notice = Some(NOTICE_NO_PROJECT.to_owned());
            }
            return MenuCommand::None;
        }
        if let Some(ItemKind::Jobs) = self.selected_kind() {
            config.build_jobs = config.build_jobs.step(self.build_machine, forward);
            return MenuCommand::Changed;
        }
        let Some(ItemKind::Choice(choice) | ItemKind::Toggle(choice)) = self.selected_kind() else {
            return MenuCommand::None;
        };
        let len = choice.values.len();
        debug_assert!(len > 0, "a choice needs values to cycle");
        let current = (choice.get)(config);
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        (choice.set)(config, next);
        MenuCommand::Changed
    }

    /// The keys that differ from the config captured at open.
    pub fn edits(&self, live: &Config) -> Vec<ConfigEdit> {
        let settings = choices()
            .filter(|(_, c)| (c.get)(live) != (c.get)(&self.original))
            .map(|(item, c)| ConfigEdit {
                table: c.table,
                key: c.key,
                value: Cow::Borrowed(match item.kind {
                    // A toggle is written as a TOML boolean.
                    ItemKind::Toggle(_) if (c.get)(live) == 1 => "true",
                    ItemKind::Toggle(_) => "false",
                    _ => c.values[(c.get)(live)],
                }),
            });
        let jobs = (live.build_jobs != self.original.build_jobs).then(|| ConfigEdit {
            table: BUILD_TABLE,
            key: "jobs",
            value: Cow::Owned(live.build_jobs.id()),
        });
        let settings = settings.chain(jobs);
        let tasks = self
            .ai
            .iter()
            .flat_map(AiMenu::changed_tasks)
            .flat_map(|(task, a)| {
                let value = |v: &Option<String>| Cow::Owned(v.clone().unwrap_or_default());
                [
                    ConfigEdit {
                        table: task.table(),
                        key: "engine",
                        value: value(&a.engine),
                    },
                    ConfigEdit {
                        table: task.table(),
                        key: "model",
                        value: value(&a.model),
                    },
                ]
            });
        let drafts = self.ai.iter().flat_map(|ai| {
            table()
                .iter()
                .flat_map(|tab| tab.sections.iter())
                .flat_map(|section| section.items.iter())
                .chain(USAGE_SECTION.items.iter())
                .filter_map(|item| match &item.kind {
                    ItemKind::Draft(choice) => Some(choice),
                    _ => None,
                })
                .flat_map(|choice| {
                    let edits = choice.edits(ai.draft(), ai.original());
                    edits.into_iter().map(|edit| (choice.rank, edit))
                })
        });
        let managed = self
            .ai
            .as_ref()
            .and_then(AiMenu::changed_managed)
            .into_iter()
            .flat_map(managed_edits);
        let projects = self
            .ai
            .iter()
            .flat_map(|ai| ai.draft().project_edits(ai.original()));
        // The save order is the rank.
        let mut ranked: Vec<(u8, ConfigEdit)> = drafts.collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        settings
            .chain(tasks)
            .chain(ranked.into_iter().map(|(_, edit)| edit))
            .chain(managed)
            .chain(projects)
            .collect()
    }

    /// A paste: goes to the custom field or the Hugging Face search when
    /// one is focused, else ignored.
    pub fn on_paste(&mut self, text: &str) {
        match self.sub_view() {
            Some(SubView::Feedback) => {
                if let Some(form) = &mut self.feedback {
                    form.paste(text);
                }
            }
            Some(SubView::AccountField) => self.account.paste(text),
            Some(SubView::Picker) => {
                if let Some(ai) = &mut self.ai {
                    ai.edit(|p| p.paste(text));
                }
            }
            Some(SubView::Usage) => self.paste_limit(text),
            Some(SubView::Connectors) => {
                self.connectors.paste(text);
                if let Some(notice) = self.connectors.take_notice() {
                    self.notice = Some(notice.into_owned());
                }
            }
            Some(SubView::Warning) | None => {}
        }
    }

    /// The config captured when the menu opened.
    pub fn original(&self) -> Config {
        self.original
    }

    /// The footer line: a pending error, else the hint of the current view.
    pub fn footer(&self) -> Footer<'_> {
        // No error or notice hides the keys of the Delete screen.
        if let Some(delete) = self
            .ai
            .as_ref()
            .and_then(AiMenu::picker)
            .and_then(Picker::delete)
        {
            return Footer::Hint(Cow::Borrowed(delete.hint()));
        }
        if let Some(error) = self.error() {
            return Footer::Error(error);
        }
        if let Some(notice) = &self.notice {
            return Footer::Hint(Cow::Owned(notice.clone()));
        }
        let view = self.sub_view();
        if view == Some(SubView::Warning) {
            return Footer::Hint(Cow::Borrowed(HINT_WARNING));
        }
        if let Some(prompt) = self.account.prompt() {
            return Footer::Hint(Cow::Owned(prompt));
        }
        if self.account.asking() && (view == Some(SubView::AccountField) || self.on_account_row()) {
            return Footer::Hint(Cow::Borrowed(HINT_ASKING));
        }
        match view {
            Some(SubView::AccountField) => {
                return Footer::Hint(match (&self.copied, self.opener) {
                    (Some(copied), _) => Cow::Owned(copied.clone()),
                    (None, true) => Cow::Borrowed(account::HINT_TOKEN),
                    (None, false) => Cow::Borrowed(account::HINT_TOKEN_COPY),
                });
            }
            Some(SubView::Feedback) => {
                if let Some(done) = &self.feedback_done {
                    return Footer::Hint(match (&self.copied, done, self.opener) {
                        (Some(copied), _, _) => Cow::Owned(copied.clone()),
                        (None, Done::Sent(_) | Done::Commented(_), true) => {
                            Cow::Borrowed(feedback::HINT_SENT)
                        }
                        (None, Done::Sent(_) | Done::Commented(_), false) => {
                            Cow::Borrowed(feedback::HINT_SENT_COPY)
                        }
                        (None, _, _) => Cow::Borrowed(feedback::HINT_DONE),
                    });
                }
                if let Some(form) = &self.feedback {
                    return match form.error() {
                        Some(error) => Footer::Error(error),
                        None => Footer::Hint(Cow::Borrowed(form.hint())),
                    };
                }
            }
            Some(SubView::Usage) => {
                let hint = if self.limit_edit.is_some() {
                    HINT_LIMIT
                } else {
                    HINT_USAGE
                };
                return Footer::Hint(Cow::Borrowed(hint));
            }
            Some(SubView::Connectors) => return Footer::Hint(self.connectors.hint()),
            // The picker's footers follow below, with its cursor row.
            Some(SubView::Picker) | Some(SubView::Warning) | None => {}
        }
        let ai = self.ai.as_ref();
        let picker = ai.and_then(AiMenu::picker);
        if picker.is_some_and(Picker::asks_cancel) {
            return Footer::Hint(Cow::Borrowed(HINT_CANCEL));
        }
        if let Some(wizard) = picker.and_then(Picker::install) {
            // Copying the manual steps says so until the next key.
            return Footer::Hint(match &self.copied {
                Some(copied) => Cow::Owned(copied.clone()),
                None => Cow::Borrowed(wizard.hint()),
            });
        }
        if let Some(ollama) = picker.and_then(Picker::ollama) {
            return Footer::Hint(Cow::Borrowed(ollama.hint()));
        }
        if let Some(hub) = picker.and_then(Picker::hub) {
            return match hub.screen() {
                Screen::Confirm(confirm) if hub.asking().is_none() => {
                    match confirm.short.as_deref() {
                        Some(short) => Footer::Error(short),
                        None => Footer::Hint(Cow::Borrowed(hub.hint())),
                    }
                }
                _ => Footer::Hint(Cow::Borrowed(hub.hint())),
            };
        }
        if picker.is_some_and(|p| p.text().is_some()) {
            return Footer::Hint(Cow::Borrowed(HINT_CUSTOM));
        }
        if let Some(copied) = &self.copied {
            return Footer::Hint(Cow::Owned(copied.clone()));
        }
        let cursor = ai.and_then(AiMenu::cursor_row);
        if cursor
            .as_ref()
            .is_some_and(|r| matches!(r.key, PickKey::Note { .. }))
        {
            return Footer::Hint(Cow::Borrowed(HINT_NOTE));
        }
        if let (Some(row), Some(picker)) = (&cursor, picker)
            && matches!(picker.level, Level::Engines)
            && matches!(row.mark, Mark::Status(ref t) if t.starts_with(REFUSED))
        {
            return Footer::Hint(Cow::Borrowed(HINT_ENGINE_REFUSED));
        }
        if let (Some(row), Some(picker)) = (&cursor, picker)
            && matches!(picker.level, Level::Engines)
            && matches!(row.mark, Mark::Status(ref t) if t.contains(" · no jail: "))
        {
            return Footer::Hint(Cow::Borrowed(HINT_ENGINE_REASON));
        }
        if let Some(row) = cursor.as_ref().filter(|r| !r.enabled) {
            // The saved models of a stopped server are disabled only because
            // it is not running; its note says how to start it.
            let stopped = match picker.map(|p| &p.level) {
                Some(Level::Models { engine }) => ai.is_some_and(|ai| ai.is_not_running(engine)),
                _ => false,
            };
            let reason = match row.key {
                PickKey::Model(_) if stopped => "not running",
                _ => disabled_reason(row),
            };
            return Footer::Hint(Cow::Owned(format!("{reason} · not selectable")));
        }
        // A warning, not a block: the account list may be stale.
        if picker.is_some() && cursor.is_some_and(|r| r.mark == Mark::NotInList) {
            return Footer::Hint(Cow::Owned(format!(
                "{NOT_IN_LIST} · kept as typed, the list may be stale"
            )));
        }
        let in_ai_view = picker.is_some() || self.on_ai_row();
        let cue = ai.and_then(|ai| match (ai.has_result(), self.checking) {
            (false, _) => Some("checking engines…"),
            (true, true) => Some("refreshing…"),
            (true, false) => None,
        });
        // `d` works only on this row, so the note names it there too.
        let delete = cue.is_none() && ai.is_some_and(AiMenu::can_delete);
        // Enter never saves and Esc at the top level discards the draft, so
        // say it while the draft differs from the saved config.
        if ai.is_some_and(AiMenu::changed) && cue.is_none() {
            let leave = if picker.is_some() {
                "Esc back"
            } else {
                "Esc discards"
            };
            let key = if delete { "d delete · " } else { "" };
            return Footer::Hint(Cow::Owned(format!(
                "unsaved changes · {key}s to save · {leave}"
            )));
        }
        if delete {
            return Footer::Hint(Cow::Borrowed(HINT_PICKER_DELETE));
        }
        Footer::Hint(match cue {
            Some(cue) if in_ai_view => {
                let leave = if picker.is_some() { "back" } else { "cancel" };
                Cow::Owned(format!("{cue} · s save · Esc {leave}"))
            }
            _ if picker.is_some() => Cow::Borrowed(HINT_PICKER),
            _ if in_ai_view => Cow::Borrowed(HINT_TASK),
            _ if self.on_updates_row() => Cow::Owned(self.updates_hint()),
            _ if self.on_account_row() => Cow::Borrowed(self.account.hint()),
            _ if self.on_feedback_row() || self.on_connectors_row() => {
                Cow::Borrowed(HINT_FEEDBACK_ROW)
            }
            _ if self.on_notify_row() => match &self.test_report {
                Some(report) => Cow::Owned(report.clone()),
                None => Cow::Borrowed(HINT_NOTIFY),
            },
            _ => Cow::Borrowed(HINT_SETTINGS),
        })
    }

    /// The footer on the Updates row.
    fn updates_hint(&self) -> String {
        if let Some(why) = self.command_shown {
            return why.footer().to_owned();
        }
        if self.checking_update {
            return "checking crates.io… · j/k move · s save · Esc cancel".to_owned();
        }
        let check = if self.can_check_update() {
            " · r check"
        } else {
            ""
        };
        match (&self.installed, &self.update) {
            (Some(done), _) => format!("Updated to {done} · restart lazarobox to use it"),
            (None, Some(_)) => format!("Enter updates{check} · j/k move · s save · Esc cancel"),
            (None, None) => format!("up to date{check} · j/k move · s save · Esc cancel"),
        }
    }

    /// Says what a copy did, in the footer, until the next press.
    pub fn set_copied(&mut self, message: String) {
        self.copied = Some(message);
    }

    /// Says what the notification test did, in the footer of the Notify rows.
    pub fn set_test_report(&mut self, message: String) {
        self.test_report = Some(message);
    }

    pub fn test_report(&self) -> Option<&str> {
        self.test_report.as_deref()
    }

    pub fn set_error(&mut self, message: String) {
        self.error = Some(message);
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Test helper: moves the cursor onto the row labelled `label` with the
    /// keys a user would press, and panics with `no row {label}` when no
    /// row has it. Bounded: it never presses more keys than there are
    /// rows of a tab times the number of tabs, so a missing label fails
    /// instead of hanging. It presses `j` through the current tab, then `Tab`,
    /// across every visible tab.
    #[cfg(test)]
    pub fn goto(&mut self, label: &str) {
        let mut config = Config::default();
        let down = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
        let next_tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        for _ in 0..self.tabs().count() {
            for _ in 0..=self.selectable() {
                if self.selected_label(&config) == Some(label) {
                    return;
                }
                self.on_key(&down, false, &mut config);
            }
            self.on_key(&next_tab, false, &mut config);
        }
        panic!("no row {label}");
    }

    /// Test helper: the rows of every visible tab, in table order. A lookup
    /// by label does not need the tab to be the active one; each tab shows
    /// its own remembered cursor.
    #[cfg(test)]
    pub fn all_rows(&self, config: &Config) -> Vec<Row> {
        let mut menu = self.clone();
        while menu.tab != 0 {
            menu.step_tab(false);
        }
        let mut rows = Vec::new();
        for _ in 0..menu.tabs().count() {
            let view = menu.view_rows();
            rows.extend(view.unwrap_or_else(|| menu.tab_rows(config)));
            menu.step_tab(true);
        }
        rows
    }

    /// Test helper: the label of the selected row, without the `* ` the
    /// Updates row wears while an update waits.
    #[cfg(test)]
    pub(crate) fn selected_label(&self, config: &Config) -> Option<&'static str> {
        self.rows(config).into_iter().find_map(|row| match row {
            Row::Item {
                label,
                selected: true,
                ..
            } => Some(label.strip_prefix("* ").unwrap_or(label)),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> impl Iterator<Item = &'static Item> {
        SECTIONS.iter().flat_map(|s| s.items.iter())
    }

    #[test]
    fn descriptor_table_is_well_formed() {
        assert!(!SECTIONS.is_empty());
        let mut paths = Vec::new();
        for section in SECTIONS {
            assert!(!section.title.is_empty());
        }
        for item in items() {
            assert!(!item.label.is_empty());
            if let ItemKind::Choice(c) = &item.kind {
                assert!(!c.table.is_empty() && !c.key.is_empty());
                assert!(c.values.len() >= 2);
                paths.push((c.table, c.key));
            }
            // A toggle may sit in the root table (empty table name).
            if let ItemKind::Toggle(c) = &item.kind {
                assert!(!c.key.is_empty());
                assert_eq!(c.values, ["off", "on"]);
                paths.push((c.table, c.key));
            }
        }
        let mut unique = paths.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), paths.len(), "duplicate key path");
    }

    fn row(label: &'static str, value: Option<&'static str>, selected: bool) -> Row {
        Row::Item {
            label,
            value: value.map(Cow::Borrowed),
            selected,
            enabled: value.is_some(),
        }
    }

    #[test]
    fn rows_list_title_then_the_settings_without_the_ai_ones() {
        let menu = MenuState::open(&Config::default());
        assert_eq!(
            menu.rows(&Config::default()),
            vec![
                Row::Title("Settings".into()),
                row("Statusline position", Some("bottom"), true),
                row("Tab bar position", Some("top"), false),
                row("Mouse", Some("on"), false),
                row("Build jobs", Some("auto (1)"), false),
                row("Updates", Some("0.15.3"), false),
                row("Feedback", Some("bug report or idea"), false),
            ]
        );
    }

    #[test]
    fn rows_show_the_live_values() {
        let mut live = Config::default();
        live.bars.statusline = BarPosition::Top;
        let rows = MenuState::open(&Config::default()).rows(&live);
        assert_eq!(rows[1], row("Statusline position", Some("top"), true));
    }

    #[test]
    fn open_selects_the_first_row_with_no_error() {
        let menu = MenuState::open(&Config::default());
        assert_eq!(menu.selected, Some(0));
        assert_eq!(menu.error(), None);
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ch(c: char) -> KeyEvent {
        key(KeyCode::Char(c))
    }

    fn selected(menu: &MenuState) -> Option<usize> {
        menu.selected
    }

    #[test]
    fn move_keys_wrap_in_both_directions() {
        for (down, up) in [(ch('j'), ch('k')), (key(KeyCode::Down), key(KeyCode::Up))] {
            let mut menu = MenuState::open(&Config::default());
            let mut config = Config::default();
            assert_eq!(menu.on_key(&down, false, &mut config), MenuCommand::None);
            assert_eq!(selected(&menu), Some(1));
            menu.on_key(&down, false, &mut config);
            assert_eq!(selected(&menu), Some(2), "the Mouse row is selectable");
            menu.on_key(&down, false, &mut config);
            assert_eq!(selected(&menu), Some(3), "so is the Build jobs row");
            menu.on_key(&down, false, &mut config);
            assert_eq!(selected(&menu), Some(4), "and the Updates row");
            menu.on_key(&down, false, &mut config);
            assert_eq!(selected(&menu), Some(5), "and the Feedback row");
            menu.on_key(&down, false, &mut config);
            assert_eq!(selected(&menu), Some(0), "wraps past the last row");
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(5), "wraps before the first row");
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(4));
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(3));
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(2));
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(1));
            menu.on_key(&up, false, &mut config);
            assert_eq!(selected(&menu), Some(0));
        }
    }

    #[test]
    fn repeat_moves_like_a_press() {
        let mut menu = MenuState::open(&Config::default());
        menu.on_key(&ch('j'), true, &mut Config::default());
        assert_eq!(selected(&menu), Some(1));
    }

    #[test]
    fn cycle_keys_change_the_selected_value() {
        let forward = [ch('l'), key(KeyCode::Right), ch(' ')];
        let backward = [ch('h'), key(KeyCode::Left)];
        for k in forward.iter().chain(&backward) {
            let mut menu = MenuState::open(&Config::default());
            let mut config = Config::default();
            assert_eq!(menu.on_key(k, false, &mut config), MenuCommand::Changed);
            assert_eq!(config.bars.statusline, BarPosition::Top, "{k:?}");
            menu.on_key(k, true, &mut config);
            assert_eq!(config.bars.statusline, BarPosition::Bottom, "wraps");
        }
    }

    #[test]
    fn cycling_acts_on_the_selected_row() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        menu.on_key(&ch('j'), false, &mut config);
        menu.on_key(&ch('h'), false, &mut config);
        assert_eq!(config.bars.tabbar, BarPosition::Bottom);
        assert_eq!(config.bars.statusline, BarPosition::Bottom);
    }

    #[test]
    fn s_saves_and_esc_cancels_on_press_only() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        assert_eq!(menu.on_key(&ch('s'), false, &mut config), MenuCommand::Save);
        assert_eq!(
            menu.on_key(&key(KeyCode::Esc), false, &mut config),
            MenuCommand::Cancel
        );
        assert_eq!(menu.on_key(&ch('s'), true, &mut config), MenuCommand::None);
        assert_eq!(
            menu.on_key(&key(KeyCode::Esc), true, &mut config),
            MenuCommand::None
        );
    }

    #[test]
    fn release_ctrl_space_and_unknown_keys_are_swallowed() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        let mut release = ch('l');
        release.kind = KeyEventKind::Release;
        let ctrl_space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);
        for k in [release, ctrl_space, ch('x'), key(KeyCode::Tab)] {
            assert_eq!(
                menu.on_key(&k, false, &mut config),
                MenuCommand::None,
                "{k:?}"
            );
        }
        assert_eq!(config, Config::default());
    }

    #[test]
    fn edits_list_only_the_changed_keys() {
        let menu = MenuState::open(&Config::default());
        assert!(menu.edits(&Config::default()).is_empty());
        let mut live = Config::default();
        live.bars.statusline = BarPosition::Top;
        let edit = |table, value| ConfigEdit {
            table,
            key: "position",
            value: Cow::Borrowed(value),
        };
        assert_eq!(menu.edits(&live), vec![edit("statusline", "top")]);
        live.bars.tabbar = BarPosition::Bottom;
        assert_eq!(
            menu.edits(&live),
            vec![edit("statusline", "top"), edit("tabbar", "bottom")]
        );
    }

    #[test]
    fn the_error_clears_on_the_next_press_which_then_acts() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        menu.set_error("boom".to_owned());
        assert_eq!(menu.error(), Some("boom"));
        menu.on_key(&ch('j'), true, &mut config);
        let mut release = ch('j');
        release.kind = KeyEventKind::Release;
        menu.on_key(&release, false, &mut config);
        assert_eq!(menu.error(), Some("boom"), "repeat and release keep it");
        assert_eq!(
            menu.on_key(&ch('l'), false, &mut config),
            MenuCommand::Changed
        );
        assert_eq!(menu.error(), None);
    }

    #[test]
    fn an_unlisted_key_clears_the_error_with_no_other_effect() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        menu.set_error("boom".to_owned());
        assert_eq!(menu.on_key(&ch('x'), false, &mut config), MenuCommand::None);
        assert_eq!(menu.error(), None);
        assert_eq!(selected(&menu), Some(0));
        assert_eq!(config, Config::default());
    }

    // Characterization: pins behaviour that already held, so they pass at once.
    #[test]
    fn shift_is_ignored_for_listed_keys_and_uppercase_is_swallowed() {
        let mut menu = MenuState::open(&Config::default());
        let mut config = Config::default();
        let shift_space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::SHIFT);
        assert_eq!(
            menu.on_key(&shift_space, false, &mut config),
            MenuCommand::Changed
        );
        assert_eq!(config.bars.statusline, BarPosition::Top);
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(
            menu.on_key(&shift_enter, false, &mut config),
            MenuCommand::Changed
        );
        assert_eq!(config.bars.statusline, BarPosition::Bottom, "cycled back");
        let upper_j = KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT);
        assert_eq!(menu.on_key(&upper_j, false, &mut config), MenuCommand::None);
        assert_eq!(selected(&menu), Some(0), "J is not j");
    }

    // Characterization: the descriptors already round-trip.
    #[test]
    fn every_choice_get_returns_what_set_stored() {
        for (item, choice) in choices() {
            for i in 0..choice.values.len() {
                let mut config = Config::default();
                (choice.set)(&mut config, i);
                assert_eq!((choice.get)(&config), i, "{}", item.label);
            }
        }
    }
}

#[cfg(test)]
mod ai_tests;

#[cfg(test)]
mod goto_tests;

#[cfg(test)]
pub(crate) mod tabs_tests;

#[cfg(test)]
mod tools_tests;

#[cfg(test)]
mod family_tests;

#[cfg(test)]
mod approval_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(test)]
mod local_only_tests;
#[cfg(test)]
mod project_row_tests;
#[cfg(test)]
mod usage_limit_tests;
#[cfg(test)]
mod usage_tests;

#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod picker_tests;

#[cfg(test)]
mod disabled_tests;

#[cfg(test)]
mod custom_flow_tests;

#[cfg(test)]
mod reanchor_tests;

#[cfg(test)]
mod llamacpp_tests;

#[cfg(test)]
mod llamacpp_probe_tests;

#[cfg(test)]
mod save_tests;

#[cfg(test)]
mod footer_tests;

#[cfg(test)]
mod guard_tests;

#[cfg(test)]
mod edits_tests;

#[cfg(test)]
mod memory_tests;

#[cfg(test)]
mod notify_tests;

#[cfg(test)]
mod profile_tests;

#[cfg(test)]
mod context_tests;

#[cfg(test)]
mod build_jobs_tests;
#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod update_tests;

#[cfg(test)]
mod orchestrator_tests;

#[cfg(test)]
mod roles_tests;

#[cfg(test)]
mod hub_tests;

#[cfg(test)]
mod account_tests;

#[cfg(test)]
mod feedback_tests;

#[cfg(test)]
mod descriptor_tests;
#[cfg(test)]
mod feedback_menu_tests;

#[cfg(test)]
mod connectors_approval_tests;
#[cfg(test)]
mod connectors_client_tests;
#[cfg(test)]
mod connectors_connect_tests;
#[cfg(test)]
mod connectors_fields_tests;
#[cfg(test)]
mod connectors_google_tests;
#[cfg(test)]
mod connectors_link_tests;
#[cfg(test)]
mod connectors_tests;

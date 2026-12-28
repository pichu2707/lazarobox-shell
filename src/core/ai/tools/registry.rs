//! The table behind the built-in tools: one `ToolDef` per tool, one `ArgDef`
//! per argument. The schema and the parse both read it, so they cannot
//! drift apart. Pure: no IO.

use serde_json::{Map, Value, json};

use super::{Access, ToolError};

/// The group a tool (or a gated argument) belongs to. A family is offered
/// only while its toggle is on; `Read`, `Pane` and `PaneRead` have no toggle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Read,
    Search,
    Write,
    Exec,
    Git,
    GitWrite,
    /// `git_branch_delete` (#979): a git write a worker may have, under the
    /// menu's Git and Git write rows. A chat gets it with `GitWrite`: see
    /// [`FamilySet::with`].
    GitBranch,
    /// `git_add` and `git_commit` (#986): the git writes a worker may have
    /// under the menu's Git and Git write rows, each asking the user. A chat
    /// gets them with `GitWrite`: see [`FamilySet::with`].
    GitStage,
    /// `git_fetch` (#973): the network verbs of git. A chat gets it with
    /// `GitWrite` ([`FamilySet::with`]), and it is offered only while `Git` is
    /// on too: the verbs need both rows.
    GitRemote,
    /// `run_in_pane`: types into the user's shell, so only a chat gets it.
    Pane,
    /// `list_panes` and `read_pane`: the pane reads, which the coordinator
    /// gets beside a chat (W11). Split from `Pane` so one family gate keeps
    /// `run_in_pane` from the coordinator in both the list and the parse.
    PaneRead,
    /// The orchestrator's `spawn_agent`, `wait`, `collect` and `cancel`.
    Orchestra,
    /// The read-only GitHub tools, run through `gh` on the host.
    Github,
    /// `gh_issue_draft`: opens the Feedback form with the model's draft. It
    /// runs no `gh`: only the user's Ctrl+S in the form sends anything.
    IssueDraft,
    /// `needs_specification`: a `simple` worker says its brief is not enough
    /// (W8c). No toggle and not in any menu set: only that toolset has it.
    Clarify,
    /// `memory_note`: the model saves a note of the project memory. Chat
    /// only, like `Pane`: never a worker, never the coordinator.
    Memory,
    /// `gh_issue_comment` and `gh_pr_create` (#543): the writes to GitHub, each one approved by
    /// the user. It comes with `Github` ([`FamilySet::with`]) and is offered
    /// only while `Write` is on too: reading issues never lets a chat write.
    GithubWrite,
    /// `run_shell`: a whole shell command line in the background. In no
    /// menu set and no toolset: nothing offers it yet, and only a chat will.
    Shell,
    /// `board_read`: the task board of the chat's folder. A toggle, for chats
    /// only: no toolset of a run has it, so no worker and no coordinator.
    Board,
}

/// The bits `GitWrite` brings and takes away with it.
const LINKED: u32 =
    1 << Family::GitBranch as u32 | 1 << Family::GitStage as u32 | 1 << Family::GitRemote as u32;

/// The bits `family` brings and takes away with it.
const fn linked(family: Family) -> u32 {
    match family {
        Family::GitWrite => LINKED,
        Family::Github => 1 << Family::GithubWrite as u32,
        _ => 0,
    }
}

/// Which families are on: a bitset, one bit per [`Family`]. The single gate
/// for what is offered and what a call may name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FamilySet(u32);

impl FamilySet {
    pub const EMPTY: FamilySet = FamilySet(0);
    /// The tools offered until a toggle is on: the 0.18.0 tools and the
    /// pane reads.
    pub const LEGACY: FamilySet = FamilySet::EMPTY
        .with(Family::Read)
        .with(Family::Pane)
        .with(Family::PaneRead);

    /// Every family: the menu with all of it on, the default ceiling.
    pub const ALL: FamilySet = FamilySet::LEGACY
        .with(Family::Search)
        .with(Family::Write)
        .with(Family::Exec)
        .with(Family::Git)
        .with(Family::GitWrite)
        .with(Family::Orchestra)
        .with(Family::Github)
        .with(Family::IssueDraft)
        .with(Family::Board);

    /// This set minus `family`.
    /// Taking `GitWrite` away takes `GitBranch`, `GitStage` and `GitRemote` with it, as
    /// [`Self::with`] brought them, and `Github` takes `GithubWrite`.
    pub const fn without(self, family: Family) -> FamilySet {
        FamilySet(self.0 & !(1 << family as u32) & !linked(family))
    }

    /// This set plus `family`. `GitWrite` brings `GitBranch` (#979),
    /// `GitStage` (#986) and `GitRemote` (#973) with it: a chat that may write git may add, commit
    /// and delete a merged branch, and a worker never holds `GitWrite`, only
    /// those two by themselves. `Github` brings `GithubWrite` (#543).
    pub const fn with(self, family: Family) -> FamilySet {
        FamilySet(self.0 | 1 << family as u32 | linked(family))
    }

    /// The families in either set.
    pub const fn union(self, other: FamilySet) -> FamilySet {
        FamilySet(self.0 | other.0)
    }

    /// The families in both sets.
    pub const fn intersect(self, other: FamilySet) -> FamilySet {
        FamilySet(self.0 & other.0)
    }

    /// Whether `family` is on. The remote verbs need both git rows (#973), so
    /// `GitRemote` counts only with `Git` beside it: one gate for the list,
    /// the parse and the host, however the set was made. The GitHub writes
    /// need `Github` and `Write` in the same way (#543).
    pub const fn contains(self, family: Family) -> bool {
        const fn bit(f: Family) -> u32 {
            1 << f as u32
        }
        let want = match family {
            Family::GitRemote => bit(Family::GitRemote) | bit(Family::Git),
            Family::GithubWrite => {
                bit(Family::GithubWrite) | bit(Family::Github) | bit(Family::Write)
            }
            other => bit(other),
        };
        self.0 & want == want
    }
}

/// The type of one argument and the limits the parse enforces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgKind {
    /// A string of at most `max` bytes.
    Str {
        max: usize,
    },
    /// An integer, clamped into `min..=max` and never refused for its size.
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    /// At most `items` strings of at most `each` bytes.
    StrList {
        items: usize,
        each: usize,
    },
    /// At most `items` integers, each at least `min`; one below is refused,
    /// never clamped, because these are ids.
    IntList {
        items: usize,
        min: i64,
    },
}

/// One argument of a tool. A `gate` makes it exist only while that family
/// is on: with the family off it is an unknown key.
#[derive(Clone, Copy, Debug)]
pub struct ArgDef {
    pub name: &'static str,
    pub kind: ArgKind,
    pub required: bool,
    pub gate: Option<Family>,
}

/// One built-in tool: what is offered and how its arguments are read.
#[derive(Clone, Copy, Debug)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub access: Access,
    pub family: Family,
    pub args: &'static [ArgDef],
}

/// A validated argument.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ArgValue {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
    Ints(Vec<i64>),
}

/// The arguments of a call that passed [`parse_args`], in `ArgDef` order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Parsed(Vec<(&'static str, ArgValue)>);

impl Parsed {
    pub fn get(&self, name: &str) -> Option<&ArgValue> {
        self.0
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, v)| v)
    }
}

/// The JSON schema of a tool, from its table: the arguments whose family is
/// in `set`, `additionalProperties: false`.
pub fn schema(def: &ToolDef, set: FamilySet) -> Value {
    let live = def
        .args
        .iter()
        .filter(|arg| arg.gate.is_none_or(|family| set.contains(family)));
    let mut properties = Map::new();
    let mut required = Vec::new();
    for arg in live {
        properties.insert(arg.name.to_owned(), kind_schema(&arg.kind));
        if arg.required {
            required.push(Value::from(arg.name));
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn kind_schema(kind: &ArgKind) -> Value {
    match kind {
        ArgKind::Str { .. } => json!({ "type": "string" }),
        ArgKind::Int { min, max } => json!({ "type": "integer", "minimum": min, "maximum": max }),
        ArgKind::Bool => json!({ "type": "boolean" }),
        ArgKind::StrList { items, .. } => {
            json!({ "type": "array", "items": { "type": "string" }, "maxItems": items })
        }
        ArgKind::IntList { items, min } => {
            json!({ "type": "array", "items": { "type": "integer", "minimum": min }, "maxItems": items })
        }
    }
}

/// Reads `args` against `defs`, in the 0.18.0 order: not an object, then per
/// argument (missing, wrong type), then an extra key, then too long. `set`
/// says which families are offered; a gated argument of a family that is off
/// is an extra key.
pub fn parse_args(defs: &[ArgDef], args: &Value, set: FamilySet) -> Result<Parsed, ToolError> {
    let object = args.as_object().ok_or(ToolError::NotAnObject)?;
    let live: Vec<&ArgDef> = defs
        .iter()
        .filter(|def| def.gate.is_none_or(|family| set.contains(family)))
        .collect();
    let mut parsed = Vec::new();
    for def in &live {
        match object.get(def.name) {
            None if def.required => return Err(ToolError::MissingArgument),
            None => {}
            Some(value) => parsed.push((def.name, typed(&def.kind, value)?)),
        }
    }
    if object
        .keys()
        .any(|key| live.iter().all(|def| def.name != key))
    {
        return Err(ToolError::ExtraArgument);
    }
    for (def, (_, value)) in live
        .iter()
        .filter(|d| object.contains_key(d.name))
        .zip(&parsed)
    {
        if too_long(&def.kind, value) {
            return Err(ToolError::TooLong);
        }
    }
    Ok(Parsed(parsed))
}

/// The value as its kind, or `WrongType`. Ints are clamped here.
fn typed(kind: &ArgKind, value: &Value) -> Result<ArgValue, ToolError> {
    let wrong = ToolError::WrongType;
    Ok(match kind {
        ArgKind::Str { .. } => ArgValue::Str(value.as_str().ok_or(wrong)?.to_owned()),
        ArgKind::Int { min, max } => {
            // A u64 past i64::MAX is only a big number: it clamps to `max`.
            let n = match (value.as_i64(), value.as_u64()) {
                (Some(n), _) => n,
                (None, Some(_)) => i64::MAX,
                (None, None) => return Err(wrong),
            };
            ArgValue::Int(n.clamp(*min, *max))
        }
        ArgKind::Bool => ArgValue::Bool(value.as_bool().ok_or(wrong)?),
        ArgKind::StrList { .. } => {
            let items = value.as_array().ok_or(wrong)?;
            let texts: Option<Vec<String>> = items
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect();
            ArgValue::List(texts.ok_or(wrong)?)
        }
        ArgKind::IntList { min, .. } => {
            let items = value.as_array().ok_or(wrong)?;
            let ints: Option<Vec<i64>> = items
                .iter()
                .map(|v| v.as_i64().filter(|n| n >= min))
                .collect();
            ArgValue::Ints(ints.ok_or(wrong)?)
        }
    })
}

fn too_long(kind: &ArgKind, value: &ArgValue) -> bool {
    match (kind, value) {
        (ArgKind::Str { max }, ArgValue::Str(text)) => text.len() > *max,
        (ArgKind::StrList { items, each }, ArgValue::List(list)) => {
            list.len() > *items || list.iter().any(|text| text.len() > *each)
        }
        (ArgKind::IntList { items, .. }, ArgValue::Ints(list)) => list.len() > *items,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ARGS: &[ArgDef] = &[
        ArgDef {
            name: "path",
            kind: ArgKind::Str { max: 8 },
            required: true,
            gate: None,
        },
        ArgDef {
            name: "timeout_secs",
            kind: ArgKind::Int { min: 1, max: 600 },
            required: false,
            gate: Some(Family::Exec),
        },
        ArgDef {
            name: "all",
            kind: ArgKind::Bool,
            required: false,
            gate: None,
        },
        ArgDef {
            name: "paths",
            kind: ArgKind::StrList { items: 2, each: 3 },
            required: false,
            gate: None,
        },
    ];

    fn set(exec: bool) -> FamilySet {
        if exec {
            FamilySet::LEGACY.with(Family::Exec)
        } else {
            FamilySet::LEGACY
        }
    }

    fn parse(args: Value, exec: bool) -> Result<Parsed, ToolError> {
        parse_args(ARGS, &args, set(exec))
    }

    // Spec (agent-tools, argument parse order): unknown -> not an object ->
    // per argument (missing, wrong type) -> extra key -> too long.
    #[test]
    fn errors_come_in_the_fixed_order() {
        assert_eq!(parse(json!([1]), true), Err(ToolError::NotAnObject));
        assert_eq!(parse(json!({}), true), Err(ToolError::MissingArgument));
        assert_eq!(
            parse(json!({"path": 1, "extra": 1}), true),
            Err(ToolError::WrongType)
        );
        assert_eq!(
            parse(json!({"path": "a", "extra": 1}), true),
            Err(ToolError::ExtraArgument)
        );
        // Too long is last: an extra key wins over an oversized value.
        assert_eq!(
            parse(json!({"path": "a".repeat(9), "extra": 1}), true),
            Err(ToolError::ExtraArgument)
        );
        assert_eq!(
            parse(json!({"path": "a".repeat(9)}), true),
            Err(ToolError::TooLong)
        );
    }

    #[test]
    fn valid_arguments_are_returned_by_name() {
        let got = parse(
            json!({"path": "abc", "all": true, "paths": ["a", "bc"]}),
            true,
        )
        .unwrap();
        assert_eq!(got.get("path"), Some(&ArgValue::Str("abc".into())));
        assert_eq!(got.get("all"), Some(&ArgValue::Bool(true)));
        assert_eq!(
            got.get("paths"),
            Some(&ArgValue::List(vec!["a".into(), "bc".into()]))
        );
        assert_eq!(got.get("timeout_secs"), None);
    }

    #[test]
    fn list_and_bool_arguments_are_type_and_size_checked() {
        let bad = |args: Value| parse(args, true);
        assert_eq!(
            bad(json!({"path": "a", "all": "yes"})),
            Err(ToolError::WrongType)
        );
        assert_eq!(
            bad(json!({"path": "a", "paths": "a"})),
            Err(ToolError::WrongType)
        );
        assert_eq!(
            bad(json!({"path": "a", "paths": [1]})),
            Err(ToolError::WrongType)
        );
        assert_eq!(
            bad(json!({"path": "a", "paths": ["a", "b", "c"]})),
            Err(ToolError::TooLong)
        );
        assert_eq!(
            bad(json!({"path": "a", "paths": ["abcd"]})),
            Err(ToolError::TooLong)
        );
    }

    // Spec: an integer outside its range is clamped, never refused.
    #[test]
    fn integers_are_clamped_to_their_range() {
        for (given, want) in [(900, 600), (0, 1), (-5, 1), (30, 30)] {
            let got = parse(json!({"path": "a", "timeout_secs": given}), true).unwrap();
            assert_eq!(
                got.get("timeout_secs"),
                Some(&ArgValue::Int(want)),
                "{given}"
            );
        }
        assert_eq!(
            parse(json!({"path": "a", "timeout_secs": 1.5}), true),
            Err(ToolError::WrongType)
        );
    }

    // "Clamped, never refused for size": a u64 past i64::MAX is just big.
    #[test]
    fn integers_past_i64_are_clamped_and_floats_are_refused() {
        let args = |n: Value| json!({"path": "a", "timeout_secs": n});
        let got = parse(args(json!(u64::MAX)), true).unwrap();
        assert_eq!(got.get("timeout_secs"), Some(&ArgValue::Int(600)));
        let got = parse(args(json!(i64::MIN)), true).unwrap();
        assert_eq!(got.get("timeout_secs"), Some(&ArgValue::Int(1)));
        assert_eq!(parse(args(json!(5.0)), true), Err(ToolError::WrongType));
    }

    // Spec: a gated argument exists only while its family is on.
    #[test]
    fn a_gated_argument_is_accepted_only_when_its_family_is_on() {
        let args = json!({"path": "a", "timeout_secs": 5});
        assert!(parse(args.clone(), true).is_ok());
        assert_eq!(parse(args, false), Err(ToolError::ExtraArgument));
    }

    fn def() -> ToolDef {
        ToolDef {
            name: "demo",
            description: "d",
            access: Access::Read,
            family: Family::Read,
            args: ARGS,
        }
    }

    // The schema is the table: the same ArgDefs the parse reads.
    #[test]
    fn the_schema_is_built_from_the_table() {
        assert_eq!(
            schema(&def(), set(false)),
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "all": {"type": "boolean"},
                    "paths": {"type": "array", "items": {"type": "string"}, "maxItems": 2},
                },
                "required": ["path"],
                "additionalProperties": false,
            })
        );
    }

    #[test]
    fn a_gated_argument_appears_in_the_schema_only_when_its_family_is_on() {
        let with = schema(&def(), set(true));
        assert_eq!(
            with["properties"]["timeout_secs"],
            json!({"type": "integer", "minimum": 1, "maximum": 600})
        );
        let without = schema(&def(), set(false));
        assert!(without["properties"].get("timeout_secs").is_none());
    }

    const EVERY_FAMILY: [Family; 19] = [
        Family::Read,
        Family::Search,
        Family::Write,
        Family::Exec,
        Family::Git,
        Family::GitWrite,
        Family::GitBranch,
        Family::GitStage,
        Family::GitRemote,
        Family::Pane,
        Family::PaneRead,
        Family::Orchestra,
        Family::Github,
        Family::IssueDraft,
        Family::Clarify,
        Family::Memory,
        Family::GithubWrite,
        Family::Shell,
        Family::Board,
    ];

    // Spec (agent-loadouts, effective set): the meet of two sets is in both.
    #[test]
    fn intersect_is_subset() {
        let a = FamilySet::EMPTY.with(Family::Read).with(Family::Write);
        let b = FamilySet::EMPTY.with(Family::Write).with(Family::Exec);
        let both = a.intersect(b);
        assert!(both.contains(Family::Write));
        assert!(!both.contains(Family::Read) && !both.contains(Family::Exec));
        assert_eq!(a.intersect(FamilySet::ALL), a);
        assert_eq!(a.intersect(FamilySet::EMPTY), FamilySet::EMPTY);
        for family in EVERY_FAMILY {
            // `Git`, `Github` and `Write` ride along: the remote verbs and the
            // GitHub writes report themselves only with them.
            let beside = FamilySet::EMPTY
                .with(Family::Git)
                .with(Family::Github)
                .with(Family::Write);
            let meet = FamilySet::ALL.intersect(beside.with(family));
            assert_eq!(meet.contains(family), FamilySet::ALL.contains(family));
        }
    }

    // Spec (agent-tools, tool families): one bit per family, so the two git
    // toggles and the rest never alias each other.
    #[test]
    fn each_family_is_its_own_bit() {
        for family in EVERY_FAMILY {
            let only = FamilySet::EMPTY.with(family);
            for other in EVERY_FAMILY {
                // The one link: `GitWrite` brings `GitBranch` (#979) and
                // `GitStage` (#986).
                let linked = family == Family::GitWrite
                    && matches!(other, Family::GitBranch | Family::GitStage);
                // The remote verbs report themselves only beside `Git`, the
                // GitHub writes only beside `Github` and `Write`.
                let alone = matches!(other, Family::GitRemote | Family::GithubWrite);
                assert_eq!(
                    only.contains(other),
                    (other == family || linked) && !alone,
                    "{family:?}/{other:?}"
                );
            }
            assert!(!FamilySet::EMPTY.contains(family), "{family:?}");
        }
    }

    // The default set (every toggle off) is exactly Read and the two pane
    // families. It is no longer the 0.18.0 tool list: `list_panes` and
    // `read_pane` joined it, in their own family since W11.
    #[test]
    fn legacy_is_read_and_pane_only() {
        for family in EVERY_FAMILY {
            let want = matches!(family, Family::Read | Family::Pane | Family::PaneRead);
            assert_eq!(FamilySet::LEGACY.contains(family), want, "{family:?}");
        }
    }

    // #979: a chat with Git write may delete a merged branch; a worker holds
    // `GitBranch` alone, and the branch family never brings the writes.
    #[test]
    fn git_write_brings_the_branch_family_and_not_the_other_way() {
        let write = FamilySet::EMPTY.with(Family::GitWrite);
        assert!(write.contains(Family::GitBranch));
        assert!(FamilySet::ALL.contains(Family::GitBranch));
        // Taking Git write away takes the branch family with it.
        let off = FamilySet::ALL.without(Family::GitWrite);
        assert!(!off.contains(Family::GitWrite) && !off.contains(Family::GitBranch));
        let branch = FamilySet::EMPTY.with(Family::GitBranch);
        assert!(!branch.contains(Family::GitWrite));
        assert!(!FamilySet::LEGACY.contains(Family::GitBranch));
    }

    // #986: a chat with Git write may add and commit; a worker holds
    // `GitStage` alone, and it never brings the identity or the re-author.
    #[test]
    fn git_write_brings_the_stage_family_and_not_the_other_way() {
        let write = FamilySet::EMPTY.with(Family::GitWrite);
        assert!(write.contains(Family::GitStage));
        assert!(FamilySet::ALL.contains(Family::GitStage));
        let off = FamilySet::ALL.without(Family::GitWrite);
        assert!(!off.contains(Family::GitWrite) && !off.contains(Family::GitStage));
        let stage = FamilySet::EMPTY.with(Family::GitStage);
        assert!(!stage.contains(Family::GitWrite) && !stage.contains(Family::GitBranch));
        assert!(!FamilySet::LEGACY.contains(Family::GitStage));
    }

    // #973 (git-remote, Toggles and tool set): the remote verbs need both git
    // rows, so the family reports itself only with `Git` beside it.
    #[test]
    fn remote_tools_need_git_and_gitwrite() {
        let both = FamilySet::EMPTY.with(Family::Git).with(Family::GitWrite);
        assert!(both.contains(Family::GitRemote));
        let write_only = FamilySet::EMPTY.with(Family::GitWrite);
        assert!(!write_only.contains(Family::GitRemote));
        let read_only = FamilySet::EMPTY.with(Family::Git);
        assert!(!read_only.contains(Family::GitRemote));
        // Taking either row away takes the remote verbs with it.
        assert!(!both.without(Family::Git).contains(Family::GitRemote));
        assert!(!both.without(Family::GitWrite).contains(Family::GitRemote));
        // The family alone, with no row on, is nothing.
        let alone = FamilySet::EMPTY.with(Family::GitRemote);
        assert!(!alone.contains(Family::GitRemote));
        assert!(!alone.contains(Family::GitWrite));
        assert!(FamilySet::ALL.contains(Family::GitRemote));
        assert!(!FamilySet::LEGACY.contains(Family::GitRemote));
    }

    // #543: writing to GitHub needs the GitHub tools and the write tools, and
    // either one off takes it away.
    #[test]
    fn github_writes_need_github_and_write() {
        let both = FamilySet::EMPTY.with(Family::Github).with(Family::Write);
        assert!(both.contains(Family::GithubWrite));
        for one in [Family::Github, Family::Write, Family::GithubWrite] {
            let only = FamilySet::EMPTY.with(one);
            assert!(!only.contains(Family::GithubWrite), "{one:?}");
        }
        for off in [Family::Github, Family::Write] {
            assert!(!both.without(off).contains(Family::GithubWrite), "{off:?}");
        }
        // Turning GitHub off and Write on again leaves nothing behind.
        let back = both.without(Family::Github).with(Family::Write);
        assert!(!back.contains(Family::GithubWrite));
        assert!(!FamilySet::LEGACY.contains(Family::GithubWrite));
        assert!(FamilySet::ALL.contains(Family::GithubWrite));
    }

    // The set was a `u16` with one spare bit left; the remote family takes it
    // and the set grows to a `u32`.
    #[test]
    fn familyset_u32_all_families_fit() {
        assert_eq!(std::mem::size_of::<FamilySet>(), 4);
        for (bit, family) in EVERY_FAMILY.iter().enumerate() {
            assert_eq!(*family as usize, bit, "{family:?} is its own bit");
        }
    }

    #[test]
    fn with_adds_a_family_and_is_idempotent() {
        let grown = FamilySet::LEGACY.with(Family::Git);
        assert!(grown.contains(Family::Git) && grown.contains(Family::Read));
        assert!(
            !FamilySet::LEGACY.contains(Family::Git),
            "the original is Copy"
        );
        assert_eq!(grown.with(Family::Git), grown);
    }

    const IDS: &[ArgDef] = &[ArgDef {
        name: "ids",
        kind: ArgKind::IntList { items: 2, min: 1 },
        required: true,
        gate: None,
    }];

    fn ids(args: Value) -> Result<Parsed, ToolError> {
        parse_args(IDS, &args, FamilySet::EMPTY)
    }

    // A list of integers: each at least `min`, at most `items` of them.
    #[test]
    fn an_integer_list_is_checked_for_type_floor_and_count() {
        let got = ids(json!({"ids": [1, 40]})).unwrap();
        assert_eq!(got.get("ids"), Some(&ArgValue::Ints(vec![1, 40])));
        for (args, want) in [
            (json!({"ids": [1, "2"]}), ToolError::WrongType),
            (json!({"ids": [1.5]}), ToolError::WrongType),
            (json!({"ids": [0]}), ToolError::WrongType),
            (json!({"ids": [-3]}), ToolError::WrongType),
            (json!({"ids": [u64::MAX]}), ToolError::WrongType),
            (json!({"ids": 7}), ToolError::WrongType),
            (json!({"ids": [1, 2, 3]}), ToolError::TooLong),
            (json!({}), ToolError::MissingArgument),
        ] {
            assert_eq!(ids(args.clone()), Err(want), "{args}");
        }
    }

    #[test]
    fn an_integer_list_schema_says_its_floor_and_count() {
        let def = ToolDef {
            name: "demo",
            description: "d",
            access: Access::Read,
            family: Family::Read,
            args: IDS,
        };
        assert_eq!(
            schema(&def, FamilySet::EMPTY)["properties"]["ids"],
            json!({
                "type": "array",
                "items": {"type": "integer", "minimum": 1},
                "maxItems": 2,
            })
        );
    }
}

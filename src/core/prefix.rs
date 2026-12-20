//! Prefix key and its action tree, kept as data so rebinding is a one-line change.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;

use super::layout::Direction;

/// A key plus the exact modifiers it must be pressed with. SHIFT is ignored
/// for character keys, because terminals report `B` with or without it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyChord {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl KeyChord {
    pub fn matches(&self, key: &KeyEvent) -> bool {
        key.code == self.code && Self::significant(key.code, key.modifiers) == self.mods
    }

    /// Modifiers that count when matching: SHIFT is already encoded in the
    /// case of a `Char`, so it is dropped for those only.
    fn significant(code: KeyCode, mods: KeyModifiers) -> KeyModifiers {
        match code {
            KeyCode::Char(_) => mods - KeyModifiers::SHIFT,
            _ => mods,
        }
    }

    /// Short text for the key hint, e.g. `q`, `Space` or `Ctrl+Space`.
    pub fn label(&self) -> String {
        let key = match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            code => code.to_string(),
        };
        if self.mods.contains(KeyModifiers::CONTROL) {
            format!("Ctrl+{key}")
        } else {
            key
        }
    }
}

/// What a key pressed after the prefix does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrefixAction {
    /// Forward the prefix itself (NUL) to the child.
    SendPrefixLiteral,
    /// Forward the alias itself (0x1D) to the child.
    SendAliasLiteral,
    RequestQuit,
    EnterCopy,
    /// Reserved for the future command viewer; no effect yet.
    ShowCommands,
    /// Opens the list of the links the focused pane shows.
    ShowLinks,
    /// The agent overview (`A`).
    ShowAgents,
    /// Opens the task board.
    OpenTasks,
    /// With the board open, the next agent that needs the user.
    NextAgent,
    Focus(Direction),
    SplitRight,
    SplitBelow,
    ClosePane,
    EnterResize,
    /// Opens the config menu. Not in the table until the `m` binding lands.
    OpenMenu,
    /// Opens a chat pane as a right split of the focused pane.
    OpenChat,
    /// Opens the note editor on the last answer of the focused chat.
    SaveNote,
    /// Unfolds or folds the memory line of the focused chat.
    ToggleMemory,
    /// Opens the tag editor of the focused chat.
    EditTags,
    /// Asks the focused chat's engine for the end-of-conversation summary.
    Summarize,
    /// Opens the full-pane transcript of the selected worker of the focused
    /// chat's orchestrator run.
    ViewWorker,
    /// Starts a new run from the newest interrupted one (agent-orchestrator S9).
    ResumeRun,
    /// Drops the newest interrupted run: it is closed and not offered again.
    DiscardRun,
    /// Opens the confirm to type the last shell block of the focused chat's
    /// last answer into a shell pane. Never runs it.
    RunInPane,
    /// Flips the focused chat between `ask` and `run` for its conversation.
    ToggleApproval,
    /// Opens the `/exec` dialog of the focused chat. Never grants.
    OpenExecGrant,
    /// Opens the `/write` dialog of the focused chat. Never grants.
    OpenWriteGrant,
    ToggleZoom,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    /// 1-based tab number.
    GotoTab(u8),
}

/// Ctrl+Space; crossterm reports the NUL byte as `Char(' ')` + CONTROL.
pub const PREFIX_KEY: KeyChord = KeyChord {
    code: KeyCode::Char(' '),
    mods: KeyModifiers::CONTROL,
};

/// Ctrl+], the second prefix key, for terminals that eat Ctrl+Space. It is a
/// fixed commitment of 1.x: not configurable, not removable. Its byte is 0x1D.
pub const ALIAS_KEY: KeyChord = KeyChord {
    code: KeyCode::Char(']'),
    mods: KeyModifiers::CONTROL,
};

/// Without keyboard enhancement flags crossterm parses 0x1D as Ctrl+5, so the
/// alias is two chords for one physical key (design D6).
pub const ALIAS_KEY_LEGACY: KeyChord = KeyChord {
    code: KeyCode::Char('5'),
    mods: KeyModifiers::CONTROL,
};

/// Whether `key` is a prefix key: Ctrl+Space or the Ctrl+] alias.
pub fn is_prefix(key: &KeyEvent) -> bool {
    [PREFIX_KEY, ALIAS_KEY, ALIAS_KEY_LEGACY]
        .iter()
        .any(|chord| chord.matches(key))
}

/// A named set of bindings opened by a key; `label` names the pending mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Group {
    pub label: &'static str,
    pub bindings: &'static [Binding],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Action(PrefixAction),
    Group(&'static Group),
}

/// One prefix binding. `description` is the human-readable text shared by the
/// key hint and a future command viewer, so the tree is the single source of
/// truth. Unhinted bindings stay out of the hint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub chord: KeyChord,
    pub description: &'static str,
    pub target: Target,
    pub hinted: bool,
}

const fn chord(c: char) -> KeyChord {
    KeyChord {
        code: KeyCode::Char(c),
        mods: KeyModifiers::NONE,
    }
}

const fn act(c: char, description: &'static str, action: PrefixAction) -> Binding {
    Binding {
        chord: chord(c),
        description,
        target: Target::Action(action),
        hinted: true,
    }
}

const fn group(c: char, description: &'static str, group: &'static Group) -> Binding {
    Binding {
        chord: chord(c),
        description,
        target: Target::Group(group),
        hinted: true,
    }
}

/// Same binding, left out of the key hint.
const fn unhinted(binding: Binding) -> Binding {
    Binding {
        hinted: false,
        ..binding
    }
}

const WINDOW: Group = Group {
    label: "WINDOW",
    bindings: &[
        act('v', "split right", PrefixAction::SplitRight),
        act('h', "split below", PrefixAction::SplitBelow),
        act('q', "close", PrefixAction::ClosePane),
        act('r', "resize", PrefixAction::EnterResize),
        act('z', "zoom", PrefixAction::ToggleZoom),
    ],
};

const TAB: Group = Group {
    label: "TAB",
    bindings: &[
        act('n', "new", PrefixAction::NewTab),
        act('c', "close", PrefixAction::CloseTab),
    ],
};

const GO: Group = Group {
    label: "GO",
    bindings: &[
        act('b', "next", PrefixAction::NextTab),
        act('B', "prev", PrefixAction::PrevTab),
    ],
};

const RUN: Group = Group {
    label: "RUN",
    bindings: &[
        act('r', "resume interrupted run", PrefixAction::ResumeRun),
        act('d', "discard interrupted run", PrefixAction::DiscardRun),
    ],
};

const BUFFER: Group = Group {
    label: "BUFFER",
    bindings: &[
        act('1', "tab 1", PrefixAction::GotoTab(1)),
        act('2', "tab 2", PrefixAction::GotoTab(2)),
        act('3', "tab 3", PrefixAction::GotoTab(3)),
        act('4', "tab 4", PrefixAction::GotoTab(4)),
        act('5', "tab 5", PrefixAction::GotoTab(5)),
        act('6', "tab 6", PrefixAction::GotoTab(6)),
        act('7', "tab 7", PrefixAction::GotoTab(7)),
        act('8', "tab 8", PrefixAction::GotoTab(8)),
        act('9', "tab 9", PrefixAction::GotoTab(9)),
    ],
};

/// Hinted entries come first so the root hint reads in table order.
pub const PREFIX_TREE: &[Binding] = &[
    group('w', "window", &WINDOW),
    group('t', "tab", &TAB),
    group('g', "go", &GO),
    group('b', "buffer", &BUFFER),
    act('[', "copy", PrefixAction::EnterCopy),
    act('m', "menu", PrefixAction::OpenMenu),
    act('c', "chat", PrefixAction::OpenChat),
    act('n', "note", PrefixAction::SaveNote),
    act('q', "quit", PrefixAction::RequestQuit),
    unhinted(act('h', "focus left", PrefixAction::Focus(Direction::Left))),
    unhinted(act('j', "focus down", PrefixAction::Focus(Direction::Down))),
    unhinted(act('k', "focus up", PrefixAction::Focus(Direction::Up))),
    unhinted(act(
        'l',
        "focus right",
        PrefixAction::Focus(Direction::Right),
    )),
    // Left out of the hint: the root hint is already 79 columns wide, and a
    // longer one would clip `q quit` on an 80-column terminal.
    unhinted(act('o', "memory", PrefixAction::ToggleMemory)),
    unhinted(act('s', "summary", PrefixAction::Summarize)),
    // Left out of the hint for the same reason: the root hint is full.
    unhinted(act('e', "type in pane", PrefixAction::RunInPane)),
    // Left out of the hint for the same reason: the root hint is full.
    unhinted(act('a', "approval: ask/run", PrefixAction::ToggleApproval)),
    // `w` is the window group, so Write takes `f` (files). Both only open the
    // dialog of the command; `y` there is what grants.
    unhinted(act('x', "Exec grant dialog", PrefixAction::OpenExecGrant)),
    unhinted(act('f', "Write grant dialog", PrefixAction::OpenWriteGrant)),
    // `t` is the tab group, so the tag editor takes the capital.
    unhinted(act('T', "tags", PrefixAction::EditTags)),
    // `w` is the window group, so the worker transcript takes the capital.
    unhinted(act('W', "worker transcript", PrefixAction::ViewWorker)),
    // Left out of the hint for the same reason: the root hint is full.
    unhinted(group('r', "run", &RUN)),
    unhinted(act('u', "links", PrefixAction::ShowLinks)),
    // `a` is the approval cycle, so the agent overview takes the capital.
    unhinted(act('A', "agents", PrefixAction::ShowAgents)),
    // `b` is the buffer group, so the board takes the capital.
    unhinted(act('B', "task board", PrefixAction::OpenTasks)),
    unhinted(act(
        'p',
        "next agent that needs you",
        PrefixAction::NextAgent,
    )),
    unhinted(act('?', "commands (reserved)", PrefixAction::ShowCommands)),
    Binding {
        chord: PREFIX_KEY,
        description: "send the prefix key to the program",
        target: Target::Action(PrefixAction::SendPrefixLiteral),
        hinted: false,
    },
    alias(ALIAS_KEY),
    alias(ALIAS_KEY_LEGACY),
];

const fn alias(chord: KeyChord) -> Binding {
    Binding {
        chord,
        description: "send the alias key (0x1D) to the program",
        target: Target::Action(PrefixAction::SendAliasLiteral),
        hinted: false,
    }
}

/// Outcome of a key pressed while the prefix (or a group) is pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Run(PrefixAction),
    Enter(&'static Group),
    Cancel,
}

/// Resolve `key` against `table`; unknown keys and Esc cancel.
pub fn lookup(table: &'static [Binding], key: &KeyEvent) -> Step {
    table
        .iter()
        .find(|binding| binding.chord.matches(key))
        .map_or(Step::Cancel, |binding| match binding.target {
            Target::Action(action) => Step::Run(action),
            Target::Group(group) => Step::Enter(group),
        })
}

/// One-line key hint (`v split right · h split below · …`) from the hinted
/// bindings, in table order, clipped by whole entries to `max_cols` columns.
pub fn hint(bindings: &[Binding], max_cols: u16) -> String {
    let entries: Vec<String> = bindings
        .iter()
        .filter(|binding| binding.hinted)
        .map(|binding| format!("{} {}", binding.chord.label(), binding.description))
        .collect();
    clip_hint(&entries, max_cols)
}

/// `entries` joined by ` · ` and clipped by whole entries (ending with `…`)
/// to `max_cols` columns; possibly empty.
pub fn clip_hint<S: AsRef<str>>(entries: &[S], max_cols: u16) -> String {
    const SEP: &str = " · ";
    const ELLIPSIS: &str = "…";
    let fits = |text: &str| Line::from(text).width() <= usize::from(max_cols);
    let join = |kept: &[S]| {
        kept.iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>()
            .join(SEP)
    };
    let full = join(entries);
    if fits(&full) {
        return full;
    }
    (1..entries.len())
        .rev()
        .map(|kept| format!("{}{SEP}{ELLIPSIS}", join(&entries[..kept])))
        .find(|clipped| fits(clipped))
        .or_else(|| fits(ELLIPSIS).then(|| ELLIPSIS.to_string()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_hint_joins_and_clips_free_entries_by_whole_entries() {
        let entries = ["j/k scroll", "v select", "y copy", "Esc exit"];
        let full = "j/k scroll · v select · y copy · Esc exit";
        assert_eq!(clip_hint(&entries, 80), full);
        assert_eq!(clip_hint(&entries, 41), full);
        assert_eq!(
            clip_hint(&entries, 40),
            "j/k scroll · v select · y copy · …"
        );
        assert_eq!(clip_hint(&entries, 25), "j/k scroll · v select · …");
        assert_eq!(clip_hint(&entries, 24), "j/k scroll · …");
        assert_eq!(clip_hint(&entries, 1), "…");
        assert_eq!(clip_hint(&entries, 0), "");
        assert_eq!(clip_hint::<&str>(&[], 10), "");
    }

    // Spec: the approval mode `auto` is gone, so no help label names it.
    #[test]
    fn no_prefix_label_mentions_the_removed_auto_approval() {
        for table in tables() {
            for binding in table {
                assert!(
                    !binding.description.to_lowercase().contains("auto"),
                    "{}",
                    binding.description
                );
            }
        }
    }

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn plain(c: char) -> KeyEvent {
        key(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn event(chord: KeyChord) -> KeyEvent {
        key(chord.code, chord.mods)
    }

    /// Every table of the tree: the root first, then each group, depth first.
    fn tables() -> Vec<&'static [Binding]> {
        fn visit(table: &'static [Binding], out: &mut Vec<&'static [Binding]>) {
            out.push(table);
            for binding in table {
                if let Target::Group(group) = binding.target {
                    visit(group.bindings, out);
                }
            }
        }
        let mut out = Vec::new();
        visit(PREFIX_TREE, &mut out);
        out
    }

    fn actions() -> Vec<PrefixAction> {
        tables()
            .into_iter()
            .flatten()
            .filter_map(|b| match b.target {
                Target::Action(action) => Some(action),
                Target::Group(_) => None,
            })
            .collect()
    }

    fn group(table: &'static [Binding], c: char) -> &'static Group {
        match lookup(table, &plain(c)) {
            Step::Enter(group) => group,
            other => panic!("{c} should open a group, got {other:?}"),
        }
    }

    #[test]
    fn prefix_key_is_ctrl_space() {
        assert_eq!(PREFIX_KEY.code, KeyCode::Char(' '));
        assert_eq!(PREFIX_KEY.mods, KeyModifiers::CONTROL);
    }

    #[test]
    fn prefix_key_chord_matches_a_ctrl_space_event() {
        assert!(PREFIX_KEY.matches(&key(KeyCode::Char(' '), KeyModifiers::CONTROL)));
        assert!(!PREFIX_KEY.matches(&key(KeyCode::Char(' '), KeyModifiers::NONE)));
    }

    // --- Table integrity ---

    #[test]
    fn chords_are_unique_within_every_group() {
        for table in tables() {
            for (i, a) in table.iter().enumerate() {
                for b in &table[i + 1..] {
                    assert_ne!(a.chord, b.chord, "duplicate chord {}", a.chord.label());
                }
            }
        }
    }

    #[test]
    fn every_binding_and_group_has_text() {
        assert!(!PREFIX_TREE.is_empty());
        for table in tables() {
            for binding in table {
                assert!(
                    !binding.description.trim().is_empty(),
                    "{} has no description",
                    binding.chord.label()
                );
                assert!(
                    !binding.chord.label().trim().is_empty(),
                    "{:?} has no label",
                    binding.chord
                );
                if let Target::Group(group) = binding.target {
                    assert!(!group.label.trim().is_empty());
                    assert!(!group.bindings.is_empty());
                }
            }
        }
    }

    #[test]
    fn prefix_key_is_bound_at_the_root_only() {
        let root = PREFIX_TREE.iter().filter(|b| b.chord == PREFIX_KEY);
        assert_eq!(
            root.map(|b| b.target).collect::<Vec<_>>(),
            [Target::Action(PrefixAction::SendPrefixLiteral)]
        );
        for table in &tables()[1..] {
            assert!(table.iter().all(|b| b.chord != PREFIX_KEY));
        }
    }

    // Spec: modal-input `m` is in the table; Not from other modes.
    #[test]
    fn m_is_a_hinted_root_leaf_that_opens_the_menu() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('m')))
            .expect("m is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::OpenMenu));
        assert_eq!(binding.description, "menu");
        assert!(binding.hinted);
    }

    // Spec: modal-input `c` is in the table, after `m` and before `q`.
    #[test]
    fn c_is_a_hinted_root_leaf_between_m_and_q_that_opens_a_chat() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('c')))
            .expect("c is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::OpenChat));
        assert_eq!(binding.description, "chat");
        assert!(binding.hinted);
        let order: Vec<char> = PREFIX_TREE
            .iter()
            .filter_map(|b| match b.chord.code {
                KeyCode::Char(c) if b.hinted => Some(c),
                _ => None,
            })
            .collect();
        let at = |c| order.iter().position(|x| *x == c).expect("listed");
        assert!(at('m') < at('c') && at('c') < at('q'), "{order:?}");
    }

    // Spec: modal-input root `n` saves the last chat answer as a note, after
    // `c` and before `q`; the `n` of the tab group stays a new tab.
    #[test]
    fn n_is_a_hinted_root_leaf_between_c_and_q_that_saves_a_note() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('n')))
            .expect("n is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::SaveNote));
        assert_eq!(binding.description, "note");
        assert!(binding.hinted);
        let order: Vec<char> = PREFIX_TREE
            .iter()
            .filter_map(|b| match b.chord.code {
                KeyCode::Char(c) if b.hinted => Some(c),
                _ => None,
            })
            .collect();
        let at = |c| order.iter().position(|x| *x == c).expect("listed");
        assert!(at('c') < at('n') && at('n') < at('q'), "{order:?}");
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('n')),
                Step::Run(PrefixAction::SaveNote)
            );
        }
    }

    // Deviation from the spec (Ctrl+T): a new chat key goes behind the prefix,
    // and `t` is the tab group, so the tag editor is the capital `T`: an
    // unhinted root leaf (the root hint is already 79 columns), bound nowhere
    // else.
    #[test]
    fn capital_t_is_an_unhinted_root_leaf_that_edits_tags() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('T')))
            .expect("T is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::EditTags));
        assert_eq!(binding.description, "tags");
        assert!(!binding.hinted);
        // `t` itself stays the tab group.
        assert!(matches!(lookup(PREFIX_TREE, &plain('t')), Step::Enter(_)));
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('T')),
                Step::Run(PrefixAction::EditTags)
            );
        }
    }

    // Spec: modal-input "Worker transcript key" (S9). `W` (capital, like `T`:
    // `w` is the window group) is an unhinted root leaf, bound nowhere else.
    #[test]
    fn capital_w_is_an_unhinted_root_leaf_that_views_a_worker() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('W')))
            .expect("W is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::ViewWorker));
        assert_eq!(binding.description, "worker transcript");
        assert!(!binding.hinted);
        assert!(matches!(lookup(PREFIX_TREE, &plain('w')), Step::Enter(_)));
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('W')),
                Step::Run(PrefixAction::ViewWorker)
            );
        }
        assert!(hint(PREFIX_TREE, 80).ends_with("q quit"));
    }

    // Spec: modal-input "Task board key" (S1b). `B` (capital: `b` is the
    // buffer group) is an unhinted root leaf, bound nowhere else.
    #[test]
    fn prefix_b_upper_opens_board() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('B')))
            .expect("B is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::OpenTasks));
        assert_eq!(binding.description, "task board");
        assert!(!binding.hinted);
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('B')),
                Step::Run(PrefixAction::OpenTasks)
            );
        }
    }

    #[test]
    fn prefix_b_lower_unchanged() {
        assert!(matches!(lookup(PREFIX_TREE, &plain('b')), Step::Enter(_)));
    }

    #[test]
    fn root_hint_omits_the_board_at_80_cols() {
        assert_eq!(width(&hint(PREFIX_TREE, 200)), 79);
        assert!(hint(PREFIX_TREE, 80).ends_with("q quit"));
        assert!(!hint(PREFIX_TREE, 200).contains("task board"));
    }

    // Spec: Restart shows an interrupted run (S9 9.1c). `r` is an unhinted
    // root group (the root hint is full): `r r` resumes the newest interrupted
    // run, `r d` discards it. No unprefixed chat key is involved.
    #[test]
    fn r_is_an_unhinted_root_group_that_resumes_or_discards_a_run() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('r')))
            .expect("r is bound at the root");
        assert!(!binding.hinted);
        let Target::Group(group) = binding.target else {
            panic!("r opens a group");
        };
        assert_eq!(
            lookup(group.bindings, &plain('r')),
            Step::Run(PrefixAction::ResumeRun)
        );
        assert_eq!(
            lookup(group.bindings, &plain('d')),
            Step::Run(PrefixAction::DiscardRun)
        );
        assert!(group.bindings.iter().all(|b| b.hinted));
        assert!(hint(PREFIX_TREE, 80).ends_with("q quit"));
    }

    // Spec: modal-input root `o` folds and unfolds the memory line of a chat.
    // It stays out of the hint (the root hint is already 79 columns); no group
    // binds it.
    #[test]
    fn o_is_an_unhinted_root_leaf_that_toggles_the_memory_line() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('o')))
            .expect("o is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::ToggleMemory));
        assert_eq!(binding.description, "memory");
        assert!(!binding.hinted);
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('o')),
                Step::Run(PrefixAction::ToggleMemory)
            );
        }
    }

    // Spec: modal-input root `s` asks for the end-of-conversation summary of a
    // chat (no direct Ctrl+letter key: they are captured outside lazarobox in
    // the user's setup). It stays out of the hint so `q quit` is never clipped
    // on an 80-column terminal; no group binds it.
    #[test]
    fn s_is_an_unhinted_root_leaf_that_requests_the_summary() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('s')))
            .expect("s is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::Summarize));
        assert_eq!(binding.description, "summary");
        assert!(!binding.hinted);
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('s')),
                Step::Run(PrefixAction::Summarize)
            );
        }
        assert!(
            hint(PREFIX_TREE, 80).ends_with("q quit"),
            "{}",
            hint(PREFIX_TREE, 80)
        );
    }

    // Spec: modal-input "Run-in-pane binding". `e` is an unhinted root leaf
    // with a description, bound nowhere else, and the hint stays within 80
    // columns.
    #[test]
    fn e_is_an_unhinted_root_leaf_that_runs_in_a_pane() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('e')))
            .expect("e is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::RunInPane));
        assert!(!binding.description.is_empty());
        assert!(!binding.hinted);
        let roots = PREFIX_TREE.iter().filter(|b| b.chord.matches(&plain('e')));
        assert_eq!(roots.count(), 1, "no duplicate key at the root");
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('e')),
                Step::Run(PrefixAction::RunInPane)
            );
        }
        assert!(Line::from(hint(PREFIX_TREE, 80)).width() <= 80);
        assert!(!hint(PREFIX_TREE, 80).contains("type in pane"));
    }

    // Spec (modal-input, approval toggle): `a` is an unhinted root leaf with a
    // description, bound nowhere else, and the root hint stays at 79 columns.
    #[test]
    fn a_is_an_unhinted_root_leaf_that_toggles_the_approval_mode() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('a')))
            .expect("a is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::ToggleApproval));
        assert!(!binding.description.is_empty());
        assert!(!binding.hinted);
        let roots = PREFIX_TREE.iter().filter(|b| b.chord.matches(&plain('a')));
        assert_eq!(roots.count(), 1, "no duplicate key at the root");
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('a')),
                Step::Run(PrefixAction::ToggleApproval)
            );
        }
        assert_eq!(width(&hint(PREFIX_TREE, 200)), 79);
        assert!(!hint(PREFIX_TREE, 200).contains("approval"));
    }

    // Spec (modal-input, grant keys): `x` and `f` are unhinted root leaves named
    // Exec and Write, bound nowhere else; the root hint is unchanged.
    #[test]
    fn x_and_f_are_unhinted_root_leaves_that_open_the_grant_dialogs() {
        for (c, action, name) in [
            ('x', PrefixAction::OpenExecGrant, "Exec"),
            ('f', PrefixAction::OpenWriteGrant, "Write"),
        ] {
            let binding = PREFIX_TREE
                .iter()
                .find(|b| b.chord.matches(&plain(c)))
                .expect("bound at the root");
            assert_eq!(binding.target, Target::Action(action));
            assert!(
                binding.description.contains(name),
                "{}",
                binding.description
            );
            assert!(!binding.description.to_lowercase().contains("run"));
            assert!(!binding.hinted);
            let roots = PREFIX_TREE.iter().filter(|b| b.chord.matches(&plain(c)));
            assert_eq!(roots.count(), 1, "no duplicate key at the root");
            for table in &tables()[1..] {
                assert_ne!(lookup(table, &plain(c)), Step::Run(action));
            }
        }
        assert_eq!(width(&hint(PREFIX_TREE, 200)), 79);
    }

    #[test]
    fn c_inside_another_group_does_not_open_a_chat() {
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('c')),
                Step::Run(PrefixAction::OpenChat)
            );
        }
    }

    #[test]
    fn m_inside_a_group_does_not_open_the_menu() {
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('m')),
                Step::Run(PrefixAction::OpenMenu)
            );
        }
    }

    #[test]
    fn question_mark_is_reserved_and_unhinted() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('?')))
            .expect("? is bound");
        assert_eq!(binding.target, Target::Action(PrefixAction::ShowCommands));
        assert!(!binding.hinted);
    }

    #[test]
    fn every_action_is_reachable_exactly_once() {
        let all = actions();
        // The alias is one key with two spellings, so its action appears twice.
        let once: Vec<_> = all
            .iter()
            .filter(|a| **a != PrefixAction::SendAliasLiteral)
            .collect();
        for (i, a) in once.iter().enumerate() {
            assert!(!once[i + 1..].contains(a), "duplicate action {a:?}");
        }
        assert_eq!(all.len() - once.len(), 2);
        for chord in [ALIAS_KEY, ALIAS_KEY_LEGACY] {
            assert_eq!(
                lookup(PREFIX_TREE, &event(chord)),
                Step::Run(PrefixAction::SendAliasLiteral),
                "{}",
                chord.label()
            );
        }
        // literal (the alias counted apart) + quit + copy + menu + chat + note + memory + summary + run + approval + exec + write + tags + worker + resume + discard + `?` + board + next agent + 4 focus + 5 window + 2 tab + 2 go + 9 goto + agents
        assert_eq!(once.len(), 43);
    }

    #[test]
    fn every_binding_is_reachable_through_lookup() {
        for table in tables() {
            for binding in table {
                let expected = match binding.target {
                    Target::Action(action) => Step::Run(action),
                    Target::Group(group) => Step::Enter(group),
                };
                assert_eq!(lookup(table, &event(binding.chord)), expected);
            }
        }
    }

    #[test]
    fn root_lists_hinted_entries_first_then_the_unhinted_ones() {
        let hinted: Vec<bool> = PREFIX_TREE.iter().map(|b| b.hinted).collect();
        let first_unhinted = hinted.iter().position(|h| !h).expect("has unhinted");
        assert!(hinted[..first_unhinted].iter().all(|h| *h));
        assert!(hinted[first_unhinted..].iter().all(|h| !*h));
        let labels: Vec<String> = PREFIX_TREE[..first_unhinted]
            .iter()
            .map(|b| b.chord.label())
            .collect();
        assert_eq!(labels, ["w", "t", "g", "b", "[", "m", "c", "n", "q"]);
    }

    #[test]
    fn groups_have_the_agreed_labels_and_bindings() {
        let expected = [
            ('w', "WINDOW", "v h q r z"),
            ('t', "TAB", "n c"),
            ('g', "GO", "b B"),
            ('b', "BUFFER", "1 2 3 4 5 6 7 8 9"),
        ];
        for (c, label, keys) in expected {
            let group = group(PREFIX_TREE, c);
            assert_eq!(group.label, label);
            let got: Vec<String> = group.bindings.iter().map(|b| b.chord.label()).collect();
            assert_eq!(got.join(" "), keys, "keys of {label}");
            assert!(group.bindings.iter().all(|b| b.hinted));
        }
    }

    #[test]
    fn the_prefix_key_cancels_inside_a_group() {
        let window = group(PREFIX_TREE, 'w');
        assert_eq!(lookup(window.bindings, &event(PREFIX_KEY)), Step::Cancel);
    }

    #[test]
    fn descriptions_name_what_each_binding_does() {
        let describe = |table: &'static [Binding], c: char| {
            table
                .iter()
                .find(|b| b.chord.matches(&plain(c)))
                .map(|b| b.description)
        };
        assert_eq!(describe(PREFIX_TREE, 'q'), Some("quit"));
        assert_eq!(describe(PREFIX_TREE, '['), Some("copy"));
        assert_eq!(describe(PREFIX_TREE, 'w'), Some("window"));
        let window = group(PREFIX_TREE, 'w').bindings;
        assert_eq!(describe(window, 'v'), Some("split right"));
        assert_eq!(describe(window, 'h'), Some("split below"));
        let go = group(PREFIX_TREE, 'g').bindings;
        assert_eq!(describe(go, 'b'), Some("next"));
        assert_eq!(describe(go, 'B'), Some("prev"));
        assert_eq!(
            describe(group(PREFIX_TREE, 'b').bindings, '3'),
            Some("tab 3")
        );
    }

    // --- lookup ---

    #[test]
    fn lookup_ctrl_space_sends_the_literal_prefix() {
        let ev = key(KeyCode::Char(' '), KeyModifiers::CONTROL);
        assert_eq!(
            lookup(PREFIX_TREE, &ev),
            Step::Run(PrefixAction::SendPrefixLiteral)
        );
    }

    #[test]
    fn lookup_q_requests_quit() {
        assert_eq!(
            lookup(PREFIX_TREE, &plain('q')),
            Step::Run(PrefixAction::RequestQuit)
        );
    }

    #[test]
    fn lookup_open_bracket_enters_copy() {
        assert_eq!(
            lookup(PREFIX_TREE, &plain('[')),
            Step::Run(PrefixAction::EnterCopy)
        );
    }

    #[test]
    fn lookup_focus_keys_and_group_keys() {
        assert_eq!(
            lookup(PREFIX_TREE, &plain('h')),
            Step::Run(PrefixAction::Focus(Direction::Left))
        );
        assert_eq!(
            lookup(PREFIX_TREE, &plain('l')),
            Step::Run(PrefixAction::Focus(Direction::Right))
        );
        // the same key means something else inside a group
        let window = group(PREFIX_TREE, 'w');
        assert_eq!(
            lookup(window.bindings, &plain('h')),
            Step::Run(PrefixAction::SplitBelow)
        );
        assert_eq!(
            lookup(window.bindings, &plain('v')),
            Step::Run(PrefixAction::SplitRight)
        );
    }

    #[test]
    fn lookup_unmapped_keys_and_esc_cancel() {
        let esc = key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(lookup(PREFIX_TREE, &esc), Step::Cancel);
        assert_eq!(lookup(PREFIX_TREE, &plain('z')), Step::Cancel);
        let window = group(PREFIX_TREE, 'w').bindings;
        assert_eq!(lookup(window, &esc), Step::Cancel);
        assert_eq!(lookup(window, &plain('x')), Step::Cancel);
    }

    #[test]
    fn lookup_requires_exact_ctrl() {
        let ctrl_q = key(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert_eq!(lookup(PREFIX_TREE, &ctrl_q), Step::Cancel);
        let space = key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(lookup(PREFIX_TREE, &space), Step::Cancel);
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(
            lookup(PREFIX_TREE, &key(KeyCode::Char(' '), ctrl_alt)),
            Step::Cancel
        );
    }

    #[test]
    fn shift_is_ignored_for_character_keys() {
        let go = group(PREFIX_TREE, 'g').bindings;
        let with = key(KeyCode::Char('B'), KeyModifiers::SHIFT);
        let without = key(KeyCode::Char('B'), KeyModifiers::NONE);
        assert_eq!(lookup(go, &with), Step::Run(PrefixAction::PrevTab));
        assert_eq!(lookup(go, &without), Step::Run(PrefixAction::PrevTab));
        // case still decides: lowercase `b` is the next tab
        assert_eq!(lookup(go, &plain('b')), Step::Run(PrefixAction::NextTab));
    }

    #[test]
    fn shift_still_counts_for_non_character_keys() {
        let enter = KeyChord {
            code: KeyCode::Enter,
            mods: KeyModifiers::NONE,
        };
        assert!(enter.matches(&key(KeyCode::Enter, KeyModifiers::NONE)));
        assert!(!enter.matches(&key(KeyCode::Enter, KeyModifiers::SHIFT)));
    }

    // --- label ---

    #[test]
    fn labels_name_the_key() {
        assert_eq!(event_chord('q', KeyModifiers::NONE).label(), "q");
        assert_eq!(event_chord('B', KeyModifiers::NONE).label(), "B");
        assert_eq!(event_chord(' ', KeyModifiers::NONE).label(), "Space");
        assert_eq!(PREFIX_KEY.label(), "Ctrl+Space");
        assert_eq!(event_chord('x', KeyModifiers::CONTROL).label(), "Ctrl+x");
        let esc = KeyChord {
            code: KeyCode::Esc,
            mods: KeyModifiers::NONE,
        };
        assert_eq!(esc.label(), "Esc");
    }

    fn event_chord(c: char, mods: KeyModifiers) -> KeyChord {
        KeyChord {
            code: KeyCode::Char(c),
            mods,
        }
    }

    // --- hint ---

    fn width(text: &str) -> u16 {
        Line::from(text).width() as u16
    }

    const FULL_ROOT: &str =
        "w window · t tab · g go · b buffer · [ copy · m menu · c chat · n note · q quit";

    #[test]
    fn group_hints_list_every_binding_in_table_order() {
        let expected = [
            (
                'w',
                "v split right · h split below · q close · r resize · z zoom",
            ),
            ('t', "n new · c close"),
            ('g', "b next · B prev"),
            (
                'b',
                "1 tab 1 · 2 tab 2 · 3 tab 3 · 4 tab 4 · 5 tab 5 · 6 tab 6 · 7 tab 7 · 8 tab 8 · 9 tab 9",
            ),
        ];
        for (c, text) in expected {
            assert_eq!(hint(group(PREFIX_TREE, c).bindings, 200), text);
        }
    }

    #[test]
    fn root_hint_lists_only_the_hinted_entries() {
        assert_eq!(hint(PREFIX_TREE, 200), FULL_ROOT);
    }

    #[test]
    fn hint_follows_the_hinted_flag_not_the_position() {
        let table = [
            act('a', "alpha", PrefixAction::NewTab),
            unhinted(act('b', "beta", PrefixAction::CloseTab)),
            act('c', "gamma", PrefixAction::NextTab),
        ];
        assert_eq!(hint(&table, 200), "a alpha · c gamma");
        assert_eq!(hint(&table[1..2], 200), "");
        assert_eq!(hint(&[], 200), "");
    }

    #[test]
    fn hint_uses_the_chord_label() {
        let table = [Binding {
            chord: PREFIX_KEY,
            ..act('x', "send", PrefixAction::SendPrefixLiteral)
        }];
        assert_eq!(hint(&table, 200), "Ctrl+Space send");
    }

    #[test]
    fn hint_fits_exactly_at_its_own_width() {
        assert_eq!(width(FULL_ROOT), 79);
        assert_eq!(hint(PREFIX_TREE, 79), FULL_ROOT);
    }

    #[test]
    fn hint_is_clipped_by_whole_entries_with_an_ellipsis() {
        assert_eq!(
            hint(PREFIX_TREE, 68),
            "w window · t tab · g go · b buffer · [ copy · m menu · c chat · …"
        );
        // the clipped text is 65 columns, so 65 still fits and 64 drops one more
        assert_eq!(hint(PREFIX_TREE, 65), hint(PREFIX_TREE, 68));
        assert_eq!(
            hint(PREFIX_TREE, 64),
            "w window · t tab · g go · b buffer · [ copy · m menu · …"
        );
        assert_eq!(
            hint(PREFIX_TREE, 55),
            "w window · t tab · g go · b buffer · [ copy · …"
        );
    }

    #[test]
    fn narrow_widths_degrade_to_an_ellipsis_then_nothing() {
        assert_eq!(hint(PREFIX_TREE, 12), "w window · …");
        assert_eq!(hint(PREFIX_TREE, 11), "…");
        assert_eq!(hint(PREFIX_TREE, 1), "…");
        assert_eq!(hint(PREFIX_TREE, 0), "");
    }

    #[test]
    fn hint_never_exceeds_the_width_nor_shows_a_partial_entry() {
        let entries: Vec<&str> = FULL_ROOT.split(" · ").collect();
        for max in 0..=70u16 {
            let text = hint(PREFIX_TREE, max);
            assert!(width(&text) <= max, "{text:?} is wider than {max}");
            if text == FULL_ROOT || text.is_empty() {
                continue;
            }
            let shown = text.strip_suffix('…').expect("clipped hint ends with …");
            let shown = shown.strip_suffix(" · ").unwrap_or(shown);
            let shown: Vec<&str> = shown.split(" · ").filter(|e| !e.is_empty()).collect();
            assert_eq!(shown, entries[..shown.len()], "partial entry at {max}");
        }
    }

    // Spec: modal-input "Prefix tree" (agent-overview). `A` (capital: `a` is the
    // approval cycle) is an unhinted root leaf that opens the agent overview.
    #[test]
    fn prefix_a_upper_leaf_valid() {
        let binding = PREFIX_TREE
            .iter()
            .find(|b| b.chord.matches(&plain('A')))
            .expect("A is bound at the root");
        assert_eq!(binding.target, Target::Action(PrefixAction::ShowAgents));
        assert!(!binding.description.is_empty());
        assert!(!binding.hinted);
        let roots = PREFIX_TREE.iter().filter(|b| b.chord.matches(&plain('A')));
        assert_eq!(roots.count(), 1, "no duplicate key at the root");
        for table in &tables()[1..] {
            assert_ne!(
                lookup(table, &plain('A')),
                Step::Run(PrefixAction::ShowAgents)
            );
        }
    }

    #[test]
    fn prefix_a_lower_still_approval() {
        assert_eq!(
            lookup(PREFIX_TREE, &plain('a')),
            Step::Run(PrefixAction::ToggleApproval)
        );
    }

    #[test]
    fn root_hint_unchanged_80_cols() {
        assert_eq!(hint(PREFIX_TREE, 200), FULL_ROOT);
        assert!(width(&hint(PREFIX_TREE, 200)) <= 80);
    }
}

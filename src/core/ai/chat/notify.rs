//! When a finished chat answer notifies the user, and how (chat-notify).
//! Pure: the decisions only; the app asks them, the runtime executes them
//! (writes the bell, runs `notify-send`).

use std::time::{Duration, Instant};

use crate::core::{
    ai::{
        agents::{AgentKey, AgentState, Transition},
        config::NotifyMode,
    },
    layout::PaneId,
};

/// How a chat turn ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ended {
    /// The final event of a normal stream (or of a summary run).
    Done,
    /// The turn failed, was interrupted or hit the answer cap: the user was
    /// waiting for it just the same.
    Error,
    /// The user stopped the turn: their own action, never worth a bell.
    Cancelled,
}

/// Whether the end of the turn of `pane` notifies at all: the mode is not
/// `off`, the turn finished by itself, and the user is not looking at it (the
/// pane is not the focused one, or the terminal window lost the focus).
pub fn should_notify(
    focused_pane: PaneId,
    window_focused: bool,
    pane: PaneId,
    ended: Ended,
    mode: NotifyMode,
) -> bool {
    mode != NotifyMode::Off
        && ended != Ended::Cancelled
        && (pane != focused_pane || !window_focused)
}

/// What a notification does once it is due.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Delivery {
    /// Ring the terminal bell now.
    pub bell: bool,
    /// Send a desktop notification.
    pub desktop: bool,
}

/// The delivery of `mode` given whether a desktop notification can be sent
/// (a display is set and `notify-send` resolves).
///
/// | mode    | desktop available | bell | desktop |
/// |---------|-------------------|------|---------|
/// | auto    | yes               | yes  | yes     |
/// | auto    | no                | yes  | no      |
/// | desktop | yes               | no   | yes     |
/// | desktop | no                | yes  | no      |
/// | bell    | any               | yes  | no      |
/// | off     | any               | no   | no      |
pub fn delivery(mode: NotifyMode, desktop_available: bool) -> Delivery {
    match mode {
        NotifyMode::Auto => Delivery {
            bell: true,
            desktop: desktop_available,
        },
        NotifyMode::Desktop => Delivery {
            bell: !desktop_available,
            desktop: desktop_available,
        },
        NotifyMode::Bell => Delivery {
            bell: true,
            desktop: false,
        },
        NotifyMode::Off => Delivery {
            bell: false,
            desktop: false,
        },
    }
}

/// Whether `mode` rings the bell before anything else is known. Whether the
/// desktop is available is only learned off the UI thread, so `desktop` rings
/// later (through [`bell_after_failed_desktop`]) when it is not.
pub fn rings_at_once(mode: NotifyMode) -> bool {
    delivery(mode, true).bell
}

/// Whether a desktop notification that failed to start rings the bell for
/// that event. Only `desktop` needs it: `auto` rang the bell already.
pub fn bell_after_failed_desktop(mode: NotifyMode) -> bool {
    mode == NotifyMode::Desktop
}

/// Whether the mode shows a desktop notification at all.
pub fn wants_desktop(mode: NotifyMode) -> bool {
    matches!(mode, NotifyMode::Auto | NotifyMode::Desktop)
}

/// Whether lazarobox plays its own sound: the flag is on and the mode shows a
/// desktop notification (`bell` and `off` stay as they are).
pub fn plays_sound(mode: NotifyMode, sound: bool) -> bool {
    sound && wants_desktop(mode)
}

/// The footer line of the test action. `desktop` and `sound` are the results
/// of the attempts that were made (`None`: not attempted); an `Err` carries
/// the short reason.
pub fn describe_test(
    mode: NotifyMode,
    desktop: Option<Result<(), String>>,
    sound: Option<Result<String, String>>,
) -> String {
    let desktop_up = matches!(desktop, Some(Ok(())));
    let mut sent = Vec::new();
    if delivery(mode, desktop_up).bell {
        sent.push("bell");
    }
    if desktop_up {
        sent.push("desktop");
    }
    let sound_label = match &sound {
        Some(Ok(player)) => Some(format!("sound ({player})")),
        _ => None,
    };
    if let Some(label) = &sound_label {
        sent.push(label);
    }
    let mut parts = Vec::new();
    if !sent.is_empty() {
        parts.push(format!("sent: {}", sent.join(" + ")));
    }
    if let Some(Err(why)) = desktop {
        parts.push(format!("desktop unavailable: {why}"));
    }
    if let Some(Err(why)) = sound {
        parts.push(format!("no sound: {why}"));
    }
    if parts.is_empty() {
        return "notify is off".to_owned();
    }
    parts.join(" · ")
}

/// The fixed text of a desktop notification. It names the pane and how the
/// turn ended, and never carries any of the answer.
pub fn body(pane: PaneId, ended: Ended) -> String {
    let n = pane.number();
    match ended {
        Ended::Done => format!("Answer ready in pane {n}"),
        Ended::Error => format!("Turn failed in pane {n}"),
        // Never asked for (a cancel does not notify), but never a failure.
        Ended::Cancelled => format!("Turn ended in pane {n}"),
    }
}

/// What an agent alert says happened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlertKind {
    /// An approval is pending: the agent cannot go on without the user.
    Waiting,
    /// An agent failed.
    Failed,
    /// A worker finished (these are grouped, see [`AlertGroup`]).
    Finished,
}

/// An alert for an agent of `pane`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Alert {
    pub kind: AlertKind,
    pub pane: PaneId,
}

/// The alert a state change of an agent raises, if any: an approval wait, a
/// failure of a worker (a chat's own failure has the end-of-turn notice), a
/// worker finishing. A cancel or a timeout never alerts, and neither does an
/// agent the user is looking at (same rule and switch as the turn end).
pub fn alert_for(
    t: &Transition,
    focused_pane: PaneId,
    window_focused: bool,
    mode: NotifyMode,
) -> Option<Alert> {
    let kind = match (t.to, t.key) {
        (AgentState::Waiting, _) => AlertKind::Waiting,
        (AgentState::Failed, AgentKey::Worker(..)) => AlertKind::Failed,
        (AgentState::Done, AgentKey::Worker(..)) => AlertKind::Finished,
        _ => return None,
    };
    let pane = t.key.pane();
    should_notify(focused_pane, window_focused, pane, Ended::Done, mode)
        .then_some(Alert { kind, pane })
}

/// The fixed text of an agent alert: the kind and the pane, nothing else.
pub fn alert_body(alert: Alert) -> String {
    let n = alert.pane.number();
    match alert.kind {
        AlertKind::Waiting => format!("Agent waiting for you in pane {n}"),
        AlertKind::Failed => format!("Agent failed in pane {n}"),
        AlertKind::Finished => format!("Worker finished in pane {n}"),
    }
}

/// How long worker finishes are gathered into one notice.
const GROUP_WINDOW: Duration = Duration::from_secs(5);

/// Worker finishes that would alert, gathered for [`GROUP_WINDOW`] from the
/// first one. The caller gives the clock.
#[derive(Default, Debug)]
pub struct AlertGroup {
    open: Option<(Instant, PaneId, u32)>,
}

impl AlertGroup {
    /// Counts a finish in `pane`, opening the window if none is open.
    pub fn add(&mut self, pane: PaneId, now: Instant) {
        match &mut self.open {
            Some((_, _, count)) => *count += 1,
            None => self.open = Some((now, pane, 1)),
        }
    }

    /// Whether a window is open (its notice is still due).
    pub fn open(&self) -> bool {
        self.open.is_some()
    }

    /// The text of the notice once the window has closed, which also ends it.
    pub fn due(&mut self, now: Instant) -> Option<String> {
        let (since, pane, count) = self.open?;
        if now < since + GROUP_WINDOW {
            return None;
        }
        self.open = None;
        Some(match count {
            1 => alert_body(Alert {
                kind: AlertKind::Finished,
                pane,
            }),
            n => format!("{n} workers finished"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: PaneId = PaneId::FIRST;

    fn other() -> PaneId {
        let mut ids = crate::core::layout::PaneIds::default();
        ids.alloc();
        ids.alloc()
    }

    const ENDS: [Ended; 3] = [Ended::Done, Ended::Error, Ended::Cancelled];

    // Spec (chat-notify): Disabled never rings.
    #[test]
    fn a_disabled_flag_never_rings() {
        for ended in ENDS {
            for window in [true, false] {
                assert!(
                    !should_notify(A, window, other(), ended, NotifyMode::Off),
                    "{ended:?}"
                );
                assert!(
                    !should_notify(A, window, A, ended, NotifyMode::Off),
                    "{ended:?}"
                );
            }
        }
    }

    // Spec: Watched answer is silent.
    #[test]
    fn a_watched_answer_is_silent() {
        for ended in [Ended::Done, Ended::Error] {
            assert!(
                !should_notify(A, true, A, ended, NotifyMode::Auto),
                "{ended:?}"
            );
        }
    }

    // Spec: Other pane rings.
    #[test]
    fn an_answer_in_another_pane_rings() {
        for ended in [Ended::Done, Ended::Error] {
            assert!(
                should_notify(A, true, other(), ended, NotifyMode::Auto),
                "{ended:?}"
            );
        }
    }

    // Spec: Unfocused window rings, even over the focused pane.
    #[test]
    fn an_unfocused_window_rings_even_on_the_focused_pane() {
        for ended in [Ended::Done, Ended::Error] {
            assert!(
                should_notify(A, false, A, ended, NotifyMode::Auto),
                "{ended:?}"
            );
            assert!(
                should_notify(A, false, other(), ended, NotifyMode::Auto),
                "{ended:?}"
            );
        }
    }

    // Spec: Cancel is silent.
    #[test]
    fn a_cancel_never_rings() {
        for window in [true, false] {
            for pane in [A, other()] {
                assert!(!should_notify(
                    A,
                    window,
                    pane,
                    Ended::Cancelled,
                    NotifyMode::Auto
                ));
            }
        }
    }

    #[test]
    fn every_enabled_mode_gates_the_same_way() {
        for mode in [NotifyMode::Auto, NotifyMode::Desktop, NotifyMode::Bell] {
            assert!(
                should_notify(A, true, other(), Ended::Done, mode),
                "{mode:?}"
            );
            assert!(!should_notify(A, true, A, Ended::Done, mode), "{mode:?}");
            assert!(
                !should_notify(A, false, A, Ended::Cancelled, mode),
                "{mode:?}"
            );
        }
    }

    // Decision table: mode x desktop availability.
    #[test]
    fn the_delivery_table() {
        let d = |bell, desktop| Delivery { bell, desktop };
        let table = [
            (NotifyMode::Auto, true, d(true, true)),
            (NotifyMode::Auto, false, d(true, false)),
            (NotifyMode::Desktop, true, d(false, true)),
            (NotifyMode::Desktop, false, d(true, false)),
            (NotifyMode::Bell, true, d(true, false)),
            (NotifyMode::Bell, false, d(true, false)),
            (NotifyMode::Off, true, d(false, false)),
            (NotifyMode::Off, false, d(false, false)),
        ];
        for (mode, available, want) in table {
            assert_eq!(delivery(mode, available), want, "{mode:?} {available}");
        }
    }

    // The bell that rings at once is the table's with the desktop up: the
    // availability is only known later, off the UI thread.
    #[test]
    fn the_immediate_bell_follows_the_table() {
        for mode in NotifyMode::ALL {
            assert_eq!(rings_at_once(mode), delivery(mode, true).bell, "{mode:?}");
        }
        assert!(rings_at_once(NotifyMode::Auto) && !rings_at_once(NotifyMode::Desktop));
    }

    #[test]
    fn only_desktop_rings_after_a_failed_spawn() {
        for mode in NotifyMode::ALL {
            assert_eq!(
                bell_after_failed_desktop(mode),
                mode == NotifyMode::Desktop,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn the_body_is_fixed_text_naming_only_the_pane() {
        assert_eq!(body(A, Ended::Done), "Answer ready in pane 1");
        assert_eq!(body(A, Ended::Error), "Turn failed in pane 1");
        // A cancel never notifies; if it ever got here it is not a failure.
        assert_eq!(body(A, Ended::Cancelled), "Turn ended in pane 1");
        assert_eq!(
            body(PaneId::for_test(42), Ended::Done),
            "Answer ready in pane 42"
        );
        for ended in ENDS {
            let text = body(other(), ended);
            assert!(
                text.is_ascii() && !text.contains(['\n', '\x1b']),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_sound_plays_only_in_auto_and_desktop_and_only_when_enabled() {
        for mode in NotifyMode::ALL {
            let want = matches!(mode, NotifyMode::Auto | NotifyMode::Desktop);
            assert_eq!(plays_sound(mode, true), want, "{mode:?}");
            assert!(!plays_sound(mode, false), "{mode:?}");
        }
    }

    #[test]
    fn the_desktop_is_wanted_in_auto_and_desktop_only() {
        for mode in NotifyMode::ALL {
            assert_eq!(
                wants_desktop(mode),
                matches!(mode, NotifyMode::Auto | NotifyMode::Desktop),
                "{mode:?}"
            );
        }
    }

    fn no<T>(why: &str) -> Option<Result<T, String>> {
        Some(Err(why.to_owned()))
    }

    #[test]
    fn the_test_report_lists_what_was_sent() {
        let ok = Some(Ok(()));
        let played = Some(Ok("canberra-gtk-play".to_owned()));
        assert_eq!(
            describe_test(NotifyMode::Auto, ok.clone(), played),
            "sent: bell + desktop + sound (canberra-gtk-play)"
        );
        assert_eq!(
            describe_test(NotifyMode::Desktop, ok.clone(), None),
            "sent: desktop"
        );
        assert_eq!(describe_test(NotifyMode::Bell, None, None), "sent: bell");
        assert_eq!(describe_test(NotifyMode::Off, None, None), "notify is off");
    }

    #[test]
    fn the_test_report_says_why_the_desktop_or_the_sound_did_not_happen() {
        assert_eq!(
            describe_test(
                NotifyMode::Auto,
                no("no notify-send on PATH"),
                no("no sound player")
            ),
            "sent: bell · desktop unavailable: no notify-send on PATH · no sound: no sound player"
        );
        // `desktop` rings the bell instead of a missing notification.
        assert_eq!(
            describe_test(NotifyMode::Desktop, no("SSH session"), None),
            "sent: bell · desktop unavailable: SSH session"
        );
        assert_eq!(
            describe_test(NotifyMode::Auto, Some(Ok(())), no("no sound player")),
            "sent: bell + desktop · no sound: no sound player"
        );
    }

    // ---- agent alerts (agent-overview S3) ----------------------------------

    use crate::core::ai::{
        agents::{AgentKey, AgentState, Transition},
        orchestra::WorkerKey,
    };
    use std::time::{Duration, Instant};

    fn chat_key() -> AgentKey {
        AgentKey::Chat(other())
    }

    fn worker_key() -> AgentKey {
        AgentKey::Worker(other(), WorkerKey::for_test(7, 1))
    }

    fn to(key: AgentKey, to: AgentState) -> Transition {
        Transition {
            key,
            from: Some(AgentState::Working),
            to,
        }
    }

    fn kind(t: Transition) -> Option<AlertKind> {
        alert_for(&t, A, true, NotifyMode::Auto).map(|a| a.kind)
    }

    #[test]
    fn alert_for_wait_fail_done() {
        assert_eq!(
            kind(to(chat_key(), AgentState::Waiting)),
            Some(AlertKind::Waiting)
        );
        assert_eq!(
            kind(to(worker_key(), AgentState::Waiting)),
            Some(AlertKind::Waiting)
        );
        assert_eq!(
            kind(to(worker_key(), AgentState::Failed)),
            Some(AlertKind::Failed)
        );
        assert_eq!(
            kind(to(worker_key(), AgentState::Done)),
            Some(AlertKind::Finished)
        );
        assert_eq!(kind(to(worker_key(), AgentState::Working)), None);
        assert_eq!(kind(to(chat_key(), AgentState::Idle)), None);
    }

    #[test]
    fn no_alert_cancel_timeout_cancelled() {
        for state in [AgentState::Cancelled, AgentState::TimedOut] {
            assert_eq!(kind(to(worker_key(), state)), None, "{state:?}");
        }
    }

    // A chat turn failure keeps the existing end-of-turn notice.
    #[test]
    fn failure_not_doubled_with_turn_end() {
        assert_eq!(kind(to(chat_key(), AgentState::Failed)), None);
    }

    #[test]
    fn watched_pane_no_alert() {
        let key = AgentKey::Chat(A);
        let t = to(key, AgentState::Waiting);
        assert_eq!(alert_for(&t, A, true, NotifyMode::Auto), None);
        let t = to(
            AgentKey::Worker(A, WorkerKey::for_test(7, 1)),
            AgentState::Done,
        );
        assert_eq!(alert_for(&t, A, true, NotifyMode::Auto), None);
    }

    #[test]
    fn window_blurred_alerts() {
        let t = to(AgentKey::Chat(A), AgentState::Waiting);
        assert!(alert_for(&t, A, false, NotifyMode::Auto).is_some());
    }

    #[test]
    fn notify_off_no_alert() {
        let t = to(chat_key(), AgentState::Waiting);
        assert_eq!(alert_for(&t, A, false, NotifyMode::Off), None);
    }

    #[test]
    fn alert_body_fixed_no_content() {
        let pane = other();
        let n = pane.number();
        for (kind, want) in [
            (
                AlertKind::Waiting,
                format!("Agent waiting for you in pane {n}"),
            ),
            (AlertKind::Failed, format!("Agent failed in pane {n}")),
            (AlertKind::Finished, format!("Worker finished in pane {n}")),
        ] {
            assert_eq!(alert_body(Alert { kind, pane }), want);
        }
    }

    fn at(base: Instant, secs: u64) -> Instant {
        base + Duration::from_secs(secs)
    }

    #[test]
    fn three_finishes_one_notice_count_3() {
        let base = Instant::now();
        let mut g = AlertGroup::default();
        for s in [0, 1, 3] {
            g.add(other(), at(base, s));
        }
        assert!(g.open());
        assert_eq!(g.due(at(base, 4)), None, "window still open");
        assert_eq!(g.due(at(base, 5)).as_deref(), Some("3 workers finished"));
        assert!(!g.open());
        assert_eq!(g.due(at(base, 9)), None, "one notice only");
    }

    #[test]
    fn one_finish_single_text() {
        let base = Instant::now();
        let mut g = AlertGroup::default();
        let pane = other();
        g.add(pane, base);
        assert_eq!(
            g.due(at(base, 5)),
            Some(alert_body(Alert {
                kind: AlertKind::Finished,
                pane
            }))
        );
    }

    #[test]
    fn windows_10s_apart_two_notices() {
        let base = Instant::now();
        let mut g = AlertGroup::default();
        g.add(other(), base);
        assert!(g.due(at(base, 5)).is_some());
        g.add(other(), at(base, 10));
        assert_eq!(g.due(at(base, 12)), None);
        assert!(g.due(at(base, 15)).is_some());
    }

    // A finish that would not alert never reaches `add`: `alert_for` says no.
    #[test]
    fn watched_finish_not_counted() {
        let base = Instant::now();
        let mut g = AlertGroup::default();
        for pane in [other(), A, other()] {
            let t = to(
                AgentKey::Worker(pane, WorkerKey::for_test(7, 1)),
                AgentState::Done,
            );
            if let Some(alert) = alert_for(&t, A, true, NotifyMode::Auto) {
                g.add(alert.pane, base);
            }
        }
        assert_eq!(g.due(at(base, 5)).as_deref(), Some("2 workers finished"));
    }

    #[test]
    fn wait_alert_not_delayed() {
        let base = Instant::now();
        let mut g = AlertGroup::default();
        g.add(other(), base);
        let wait = alert_for(
            &to(chat_key(), AgentState::Waiting),
            A,
            true,
            NotifyMode::Auto,
        )
        .expect("an alert at once");
        assert_eq!(wait.kind, AlertKind::Waiting);
        assert!(g.open(), "the window is unaffected");
        assert_eq!(
            g.due(at(base, 5)).as_deref(),
            Some("Worker finished in pane 2")
        );
    }
}

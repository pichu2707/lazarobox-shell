//! Chat guardrails (#911, S2): a worker's turn is restored with the pane's
//! vault before its transcript, its ledger and its report (I2).

use super::*;
use crate::core::ai::memory::local::pii::PiiKind;

#[tokio::test]
async fn a_worker_turn_is_restored_before_the_transcript_and_the_report() {
    let guard = SessionGuard::default();
    guard
        .lock()
        .unwrap()
        .placeholder(PiiKind::Email, "ana@example.com");
    let (events, mut seen) = mpsc::unbounded_channel();
    let key = WorkerKey::for_test(1, 1);
    let trace = Tracer::new(events, pane(), key);
    let (tx, rx) = mpsc::channel(TURN_CHANNEL);
    let route = Route::new(key, trace.clone(), tx.clone(), Arc::new(Unwired));
    let adapter: BoxFuture<'static, ()> = Box::pin(async move {
        for event in [
            StreamEvent::Delta("sent to [EMA".into()),
            StreamEvent::Delta("IL_1], not [EMAIL_9]".into()),
            StreamEvent::Done(Finish::Stop),
        ] {
            let _ = tx.send(event).await;
        }
    });
    let reported = drive(
        adapter,
        rx,
        ("claude", None),
        (&trace, &route, &guard),
        true,
    )
    .await;
    let [WorkerEvent::Done { text }] = reported.as_slice() else {
        panic!("one Done, got {reported:?}");
    };
    assert_eq!(text, "sent to ana@example.com, not [EMAIL_9]");
    trace.flush();
    let mut shown = String::new();
    while let Ok((
        _,
        OrchestraEvent::Trace {
            item: TraceItem::Text(t),
            ..
        },
    )) = seen.try_recv()
    {
        shown.push_str(&t);
    }
    assert_eq!(shown, "sent to ana@example.com, not [EMAIL_9]");
}

// W2: a worker on a local engine was never masked: its text stays as it is
// although the pane's vault holds entries.
#[tokio::test]
async fn a_local_worker_turn_is_not_restored() {
    let guard = SessionGuard::default();
    guard
        .lock()
        .unwrap()
        .placeholder(PiiKind::Email, "ana@example.com");
    let (events, _seen) = mpsc::unbounded_channel();
    let key = WorkerKey::for_test(1, 1);
    let trace = Tracer::new(events, pane(), key);
    let (tx, rx) = mpsc::channel(TURN_CHANNEL);
    let route = Route::new(key, trace.clone(), tx.clone(), Arc::new(Unwired));
    let adapter: BoxFuture<'static, ()> = Box::pin(async move {
        for event in [
            StreamEvent::Delta("sent to [EMAIL_1]".into()),
            StreamEvent::Done(Finish::Stop),
        ] {
            let _ = tx.send(event).await;
        }
    });
    let reported = drive(
        adapter,
        rx,
        ("ollama", None),
        (&trace, &route, &guard),
        false,
    )
    .await;
    let [WorkerEvent::Done { text }] = reported.as_slice() else {
        panic!("one Done, got {reported:?}");
    };
    assert_eq!(text, "sent to [EMAIL_1]");
}

// Chat guardrails (#911, S4): the goal of a run is masked at E1 with the
// vault of the chat, so a worker and the chat number the same value alike.

/// One worker turn whose runner masks the request as `runner_live` does
/// (E1, with the guard the turn runs in) and answers with the prompt it got.
async fn worker_turn(cloud: bool, guard: &SessionGuard, goal: &str) -> (String, String) {
    let (events, _seen) = mpsc::unbounded_channel();
    let key = WorkerKey::for_test(1, 1);
    let trace = Tracer::new(events, pane(), key);
    let (tx, _rx) = mpsc::channel(TURN_CHANNEL);
    let route = Route::new(key, trace.clone(), tx, Arc::new(Unwired));
    let sent: Arc<std::sync::Mutex<String>> = Arc::default();
    let seen = sent.clone();
    let runner: Runner = Arc::new(move |request, tx| {
        let seen = seen.clone();
        Box::pin(async move {
            let vault = crate::runtime::chat::note_guard(true);
            let (guarded, _) = crate::core::ai::guard::egress(
                request,
                &mut crate::core::ai::guard::open(&vault),
                cloud,
            );
            let prompt = guarded.messages[0].content.clone();
            *seen.lock().unwrap() = prompt.clone();
            let _ = tx.send(StreamEvent::Delta(format!("got: {prompt}"))).await;
            let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
        })
    });
    let request = ChatRequest {
        local_only: None,
        connectors: None,
        drive_grant: None,
        cache: Default::default(),
        engine: "claude".into(),
        model: None,
        system: String::new(),
        memory: None,
        messages: vec![ChatMessage {
            role: Role::User,
            content: goal.into(),
        }],
        tools: Tools::Off,
        families: FamilySet::LEGACY,
        ollama: Default::default(),
        github_read: false,
        shell_blocked: false,
        typed: Vec::new(),
        cloud: None,
    };
    let turn = Turn {
        runner,
        request,
        session: None,
        own: Pending::new(),
        deadline: Duration::from_secs(5),
        trace,
        route,
        guard: guard.clone(),
    };
    let reported = turn.run().await.expect("the turn ends");
    let Some(WorkerEvent::Done { text }) = reported.last() else {
        panic!("a Done, got {reported:?}");
    };
    (sent.lock().unwrap().clone(), text.clone())
}

#[tokio::test]
async fn the_goal_of_a_cloud_worker_is_masked_with_the_vault_of_the_chat_and_its_report_restored() {
    let guard = SessionGuard::default();
    guard
        .lock()
        .unwrap()
        .placeholder(PiiKind::Email, "bob@example.com");
    let goal = "email ana@example.com and bob@example.com the report";
    let (sent, reported) = worker_turn(true, &guard, goal).await;
    assert_eq!(sent, "email [EMAIL_2] and [EMAIL_1] the report");
    assert_eq!(reported, format!("got: {goal}"));
    assert_eq!(guard.lock().unwrap().len(), 2, "the chat's vault grew");
}

#[tokio::test]
async fn a_local_worker_gets_the_real_value_and_the_vault_stays_as_it_was() {
    let guard = SessionGuard::default();
    let goal = "email ana@example.com the report";
    let (sent, _) = worker_turn(false, &guard, goal).await;
    assert_eq!(sent, goal);
    assert!(guard.lock().unwrap().is_empty());
}

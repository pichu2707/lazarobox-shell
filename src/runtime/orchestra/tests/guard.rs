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
    let reported = drive(adapter, rx, ("claude", None), (&trace, &route, &guard)).await;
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

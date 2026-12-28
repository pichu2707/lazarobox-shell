//! The store thread against real SQLite files in temp dirs.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::Connection;
use tempfile::TempDir;
use tokio::sync::mpsc;

use super::*;
use crate::{
    core::{
        ai::chat::{
            MsgStatus,
            engine::Role,
            store::{ERROR_MAX, LinkKind, StoredMessage},
        },
        ai::orchestra::record::{RunPhase, RunRecord, WorkerRecord},
        layout::PaneId,
    },
    runtime::chat_store::open_as,
};

fn me() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

fn db_path(dir: &TempDir) -> PathBuf {
    dir.path().join("lazarobox").join("chat.db")
}

fn pane() -> PaneId {
    PaneId::FIRST
}

fn msg(role: Role, text: &str, status: MsgStatus) -> StoredMessage {
    StoredMessage {
        role,
        text: text.into(),
        status,
        engine: "ollama".into(),
        model: Some("llama3".into()),
        github_read: false,
    }
}

fn user(text: &str) -> StoredMessage {
    msg(Role::User, text, MsgStatus::Complete)
}

fn reply_msg(text: &str, status: MsgStatus) -> StoredMessage {
    msg(Role::Assistant, text, status)
}

fn create(first: StoredMessage, open: Vec<i64>) -> StoreCmd {
    StoreCmd::Create {
        pane: pane(),
        profile: "programmer".into(),
        tag: Some("proj".into()),
        extras: vec![],
        first,
        origin: None,
        folder: None,
        open,
    }
}

fn append(conversation: i64, message: StoredMessage) -> StoreCmd {
    StoreCmd::Append {
        pane: pane(),
        conversation: Some(conversation),
        message,
    }
}

/// An append that names only the pane: the thread knows its conversation.
fn append_for_pane(message: StoredMessage) -> StoreCmd {
    StoreCmd::Append {
        pane: pane(),
        conversation: None,
        message,
    }
}

fn worker_at(db: &Path) -> Worker {
    let db = db.to_path_buf();
    Worker::new(move || open_as(&db, me()))
}

/// A worker on a fresh store, plus a second connection to look inside it.
fn fixture() -> (TempDir, Worker, Connection) {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let mut worker = worker_at(&db);
    // Open the store with a first, throwaway-free call: the schema must exist
    // before the inspector connects.
    let probe = worker.handle(create(user("probe"), vec![]));
    let Some(StoreReply::Created { conversation, .. }) = probe else {
        panic!("probe not created: {probe:?}");
    };
    let conn = Connection::open(&db).unwrap();
    conn.execute("DELETE FROM conversations WHERE id = ?1", [conversation])
        .unwrap();
    (dir, worker, conn)
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn created_id(reply: Option<StoreReply>) -> i64 {
    match reply {
        Some(StoreReply::Created { conversation, .. }) => conversation,
        other => panic!("expected Created, got {other:?}"),
    }
}

/// `(seq, role, content, status)` of a conversation, in order.
fn rows(conn: &Connection, id: i64) -> Vec<(i64, String, String, String)> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, role, content, status FROM messages
             WHERE conversation_id = ?1 ORDER BY seq",
        )
        .unwrap();
    stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn seed(conn: &Connection, n: usize) {
    for i in 0..n {
        let stamp = 1_000 + i as i64;
        conn.execute(
            "INSERT INTO conversations(id, created_at, updated_at, profile, title)
             VALUES (?1, ?2, ?2, 'analyst', ?3)",
            (1_000 + i as i64, stamp, format!("t{i}")),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages(conversation_id, seq, role, content, engine, model, status, created_at)
             VALUES (?1, 1, 'user', 'hi', 'ollama', NULL, 'complete', ?2)",
            (1_000 + i as i64, stamp),
        )
        .unwrap();
    }
}

fn exists(conn: &Connection, id: i64) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM conversations WHERE id = ?1",
        [id],
        |r| r.get::<_, i64>(0),
    )
    .unwrap()
        == 1
}

// ---- saving (7.1) ----------------------------------------------------------

#[test]
fn the_first_send_creates_a_conversation_with_profile_tag_and_message() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hello"), vec![])));
    assert_eq!(
        rows(&conn, id),
        vec![(1, "user".into(), "hello".into(), "complete".into())]
    );
    let (profile, tag, project): (String, String, i64) = conn
        .query_row(
            "SELECT c.profile, t.tag, t.is_project FROM conversations c
             JOIN tags t ON t.conversation_id = c.id WHERE c.id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (profile.as_str(), tag.as_str(), project),
        ("programmer", "proj", 1)
    );
}

#[test]
fn the_title_is_the_first_line_of_the_first_message_cut_short() {
    let (_dir, mut worker, conn) = fixture();
    let long = format!("first line {}\nsecond", "x".repeat(200));
    let id = created_id(worker.handle(create(user(&long), vec![])));
    let title: String = conn
        .query_row("SELECT title FROM conversations WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(title.starts_with("first line x"));
    assert!(!title.contains('\n'));
    assert!(title.chars().count() <= 80);
}

#[test]
fn a_conversation_without_a_tag_stores_no_tag_row() {
    let (_dir, mut worker, conn) = fixture();
    let cmd = StoreCmd::Create {
        pane: pane(),
        profile: "analyst".into(),
        tag: None,
        extras: vec![],
        first: user("hi"),
        origin: None,
        folder: None,
        open: vec![],
    };
    created_id(worker.handle(cmd));
    assert_eq!(count(&conn, "tags"), 0);
}

#[test]
fn appends_land_in_order_with_their_status_engine_and_model() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q1"), vec![])));
    for (text, status) in [
        ("a1", MsgStatus::Complete),
        ("Hel", MsgStatus::Cancelled),
        ("cut", MsgStatus::Interrupted),
        ("big", MsgStatus::Truncated),
    ] {
        assert_eq!(worker.handle(append(id, reply_msg(text, status))), None);
    }
    let got: Vec<_> = rows(&conn, id)
        .into_iter()
        .map(|(seq, _, text, status)| (seq, text, status))
        .collect();
    assert_eq!(
        got,
        vec![
            (1, "q1".into(), "complete".into()),
            (2, "a1".into(), "complete".into()),
            (3, "Hel".into(), "cancelled".into()),
            (4, "cut".into(), "interrupted".into()),
            (5, "big".into(), "truncated".into()),
        ]
    );
    let (engine, model): (String, Option<String>) = conn
        .query_row(
            "SELECT engine, model FROM messages WHERE conversation_id = ?1 AND seq = 2",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (engine.as_str(), model.as_deref()),
        ("ollama", Some("llama3"))
    );
}

#[test]
fn an_append_keeps_the_conversation_alive() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 1);
    worker.handle(append(1_000, reply_msg("late", MsgStatus::Complete)));
    let updated: i64 = conn
        .query_row(
            "SELECT updated_at FROM conversations WHERE id = 1000",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(updated > 1_000_000, "updated_at is the clock, not the seed");
}

// Spec (Saving conversations): an answer that failed after partial text is
// stored with status `error`.
#[test]
fn an_error_answer_is_stored_with_its_partial_text() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(
        worker.handle(append(id, reply_msg("par", MsgStatus::Error))),
        None
    );
    let stored = rows(&conn, id);
    assert_eq!(stored.len(), 2);
    assert_eq!(
        (
            stored[1].1.as_str(),
            stored[1].2.as_str(),
            stored[1].3.as_str()
        ),
        ("assistant", "par", "error")
    );
}

// The thread maps a pane to the conversation it created, so a pane need not
// wait for the id before it appends.
#[test]
fn an_append_that_names_only_the_pane_lands_in_its_conversation() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(
        worker.handle(append_for_pane(reply_msg("A", MsgStatus::Complete))),
        None
    );
    assert_eq!(rows(&conn, id).len(), 2);
    // Another pane's append is not misplaced.
    let other = StoreCmd::Append {
        pane: PaneId::for_test(9),
        conversation: None,
        message: user("stray"),
    };
    assert_eq!(worker.handle(other), None);
    assert_eq!(rows(&conn, id).len(), 2);
    assert_eq!(count(&conn, "messages"), 2);
}

#[test]
fn an_append_after_a_failed_create_is_dropped_silently() {
    let (_dir, mut worker, conn) = fixture();
    let other = PaneId::for_test(9);
    break_writes(&conn);
    let made = worker.handle(StoreCmd::Create {
        pane: other,
        profile: "programmer".into(),
        tag: None,
        extras: vec![],
        first: user("q"),
        origin: None,
        folder: None,
        open: vec![],
    });
    assert!(failed(made));
    mend_writes(&conn);
    let late = StoreCmd::Append {
        pane: other,
        conversation: None,
        message: reply_msg("A", MsgStatus::Complete),
    };
    assert_eq!(worker.handle(late), None);
    assert_eq!(count(&conn, "messages"), 0);
}

#[test]
fn stored_text_is_sanitized() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("x\u{1b}[31my"), vec![])));
    worker.handle(append(id, reply_msg("a\u{1b}[31mb", MsgStatus::Complete)));
    let got: Vec<_> = rows(&conn, id).into_iter().map(|r| r.2).collect();
    assert_eq!(got, vec!["xy".to_string(), "ab".to_string()]);
}

#[test]
fn commands_over_the_thread_run_in_the_order_sent() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, mut rx) = mpsc::channel(8);
    let handle = {
        let db = db.clone();
        spawn(move || open_as(&db, me()), tx)
    };
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Created { conversation, .. }) = rx.blocking_recv() else {
        panic!("no Created reply");
    };
    for i in 0..5 {
        handle.send(append(conversation, user(&format!("m{i}"))));
    }
    handle.shutdown(Duration::from_secs(2));
    let conn = Connection::open(&db).unwrap();
    let texts: Vec<_> = rows(&conn, conversation).into_iter().map(|r| r.2).collect();
    assert_eq!(texts, ["q", "m0", "m1", "m2", "m3", "m4"]);
    assert!(rx.try_recv().is_err(), "appends that succeed send no reply");
}

#[test]
fn a_session_that_never_chats_never_touches_the_data_directory() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, _rx) = mpsc::channel(1);
    let handle = {
        let db = db.clone();
        spawn(move || open_as(&db, me()), tx)
    };
    handle.shutdown(Duration::from_secs(2));
    assert!(!db.exists() && !db.parent().unwrap().exists());
}

// ---- retention (7.2) -------------------------------------------------------

#[test]
fn the_201st_conversation_evicts_the_one_with_the_oldest_activity() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    let reply = worker.handle(create(user("new"), vec![]));
    let id = created_id(reply.clone());
    assert!(matches!(
        reply,
        Some(StoreReply::Created { evicted: true, .. })
    ));
    assert_eq!(count(&conn, "conversations"), 200);
    assert!(!exists(&conn, 1_000), "the oldest is gone");
    assert!(exists(&conn, 1_001));
    assert!(exists(&conn, id));
    assert_eq!(count(&conn, "messages"), 200, "its messages went with it");
}

#[test]
fn recent_activity_keeps_the_oldest_by_creation_alive() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    conn.execute(
        "UPDATE conversations SET updated_at = 9999999 WHERE id = 1000",
        [],
    )
    .unwrap();
    created_id(worker.handle(create(user("new"), vec![])));
    assert!(exists(&conn, 1_000));
    assert!(!exists(&conn, 1_001), "the next oldest by activity went");
}

#[test]
fn tags_do_not_protect_a_conversation() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    conn.execute(
        "INSERT INTO tags(conversation_id, tag, is_project) VALUES (1000, 'keep', 0)",
        [],
    )
    .unwrap();
    created_id(worker.handle(create(user("new"), vec![])));
    assert!(!exists(&conn, 1_000));
    let tags: i64 = conn
        .query_row("SELECT COUNT(*) FROM tags WHERE tag = 'keep'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(tags, 0);
}

#[test]
fn an_open_conversation_is_skipped() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    created_id(worker.handle(create(user("new"), vec![1_000])));
    assert!(exists(&conn, 1_000), "open in a pane, so it stays");
    assert!(!exists(&conn, 1_001), "the next oldest went");
}

#[test]
fn a_store_over_the_limit_is_trimmed_to_it() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 205);
    created_id(worker.handle(create(user("new"), vec![])));
    assert_eq!(count(&conn, "conversations"), 200);
    assert!(!exists(&conn, 1_005));
    assert!(exists(&conn, 1_006));
}

#[test]
fn below_the_limit_nothing_is_evicted_and_nothing_is_announced() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 199);
    let reply = worker.handle(create(user("new"), vec![]));
    assert!(matches!(
        reply,
        Some(StoreReply::Created { evicted: false, .. })
    ));
    assert_eq!(count(&conn, "conversations"), 200);
    assert!(exists(&conn, 1_000));
}

#[test]
fn an_evicted_conversation_leaves_no_trace_in_the_file() {
    let (dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    conn.execute(
        "UPDATE messages SET content = 'ZZ-MARKER-ZZ' WHERE conversation_id = 1000",
        [],
    )
    .unwrap();
    created_id(worker.handle(create(user("new"), vec![])));
    let has = |p: &Path| {
        fs::read(p)
            .unwrap_or_default()
            .windows(12)
            .any(|w| w == b"ZZ-MARKER-ZZ")
    };
    let db = db_path(&dir);
    assert!(!has(&db));
    let mut journal = db.as_os_str().to_owned();
    journal.push("-journal");
    assert!(!has(Path::new(&journal)));
}

// ---- degrade (7.3) ---------------------------------------------------------

fn run_once(path: Option<PathBuf>, cmd: StoreCmd) -> StoreReply {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = spawn_at(path, tx);
    handle.send(cmd);
    let reply = rx.blocking_recv().expect("a reply");
    handle.shutdown(Duration::from_secs(2));
    reply
}

fn assert_unavailable(reply: StoreReply) {
    let StoreReply::Unavailable { pane: from, reason } = reply else {
        panic!("expected Unavailable, got {reply:?}");
    };
    assert_eq!(from, pane());
    assert!(
        !reason.is_empty() && reason.chars().count() <= ERROR_MAX,
        "{reason}"
    );
    assert!(!reason.contains('\u{1b}'));
}

#[test]
fn a_corrupt_file_is_unavailable_and_its_bytes_are_untouched() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let junk: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    fs::write(&db, &junk).unwrap();

    assert_unavailable(run_once(Some(db.clone()), create(user("hi"), vec![])));
    assert!(
        fs::read(&db).unwrap() == junk,
        "the corrupt file was changed"
    );
}

#[test]
fn a_data_directory_that_cannot_be_created_is_unavailable() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lazarobox"), b"a file in the way").unwrap();
    assert_unavailable(run_once(Some(db_path(&dir)), create(user("hi"), vec![])));
}

#[test]
fn no_path_is_unavailable() {
    assert_unavailable(run_once(None, create(user("hi"), vec![])));
}

#[test]
fn an_unavailable_store_stays_unavailable_for_every_create() {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = spawn_at(None, tx);
    handle.send(create(user("1"), vec![]));
    handle.send(create(user("2"), vec![]));
    assert_unavailable(rx.blocking_recv().unwrap());
    assert_unavailable(rx.blocking_recv().unwrap());
    handle.shutdown(Duration::from_secs(2));
}

fn break_writes(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER no_writes BEFORE INSERT ON messages
         BEGIN SELECT RAISE(ABORT, 'disk on fire'); END;",
    )
    .unwrap();
}

fn mend_writes(conn: &Connection) {
    conn.execute_batch("DROP TRIGGER no_writes").unwrap();
}

fn failed(reply: Option<StoreReply>) -> bool {
    match reply {
        Some(StoreReply::Failed { notify, .. }) => notify,
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn a_failing_write_is_notified_once_per_run() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    break_writes(&conn);
    assert!(
        failed(worker.handle(append(id, user("two")))),
        "first failure"
    );
    assert!(
        !failed(worker.handle(append(id, user("three")))),
        "same run"
    );

    mend_writes(&conn);
    assert_eq!(worker.handle(append(id, user("four"))), None);
    break_writes(&conn);
    assert!(failed(worker.handle(append(id, user("five")))), "a new run");
}

#[test]
fn a_failed_create_leaves_no_half_conversation() {
    let (_dir, mut worker, conn) = fixture();
    break_writes(&conn);
    assert!(failed(worker.handle(create(user("q"), vec![]))));
    assert_eq!(count(&conn, "conversations"), 0);
    assert_eq!(count(&conn, "tags"), 0);
}

#[test]
fn an_append_to_a_missing_conversation_fails() {
    let (_dir, mut worker, _conn) = fixture();
    assert!(failed(worker.handle(append(424_242, user("x")))));
}

#[test]
fn a_blocked_store_does_not_block_the_sender() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, mut rx) = mpsc::channel(4);
    let handle = {
        let db = db.clone();
        spawn(move || open_as(&db, me()), tx)
    };
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Created { conversation, .. }) = rx.blocking_recv() else {
        panic!("no Created reply");
    };
    // Another process holds the write lock; the append waits on it.
    let holder = Connection::open(&db).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    for i in 0..50 {
        handle.send(append(conversation, user(&format!("m{i}"))));
    }
    // 50 sends take microseconds; the lock is held until released below, so
    // any wait on the database would run into the 2 s busy timeout. 1 s keeps
    // the assertion meaningful while leaving slow CI machines ample headroom.
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "send waited for the database"
    );
    holder.execute_batch("ROLLBACK").unwrap();
    handle.shutdown(Duration::from_secs(5));
}

#[test]
fn quit_flushes_what_was_queued_before_it() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, mut rx) = mpsc::channel(4);
    let handle = {
        let db = db.clone();
        spawn(move || open_as(&db, me()), tx)
    };
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Created { conversation, .. }) = rx.blocking_recv() else {
        panic!("no Created reply");
    };
    handle.send(append(conversation, reply_msg("Hel", MsgStatus::Cancelled)));
    handle.send(append(conversation, user("last")));
    handle.shutdown(Duration::from_secs(2));

    let conn = Connection::open(&db).unwrap();
    let got: Vec<_> = rows(&conn, conversation)
        .into_iter()
        .map(|r| (r.2, r.3))
        .collect();
    assert_eq!(
        got,
        vec![
            ("q".into(), "complete".into()),
            ("Hel".into(), "cancelled".into()),
            ("last".into(), "complete".into()),
        ]
    );
}

#[test]
fn shutdown_gives_up_at_its_bound() {
    let (tx, _rx) = mpsc::channel(1);
    let handle = spawn(
        || {
            std::thread::sleep(Duration::from_secs(30));
            Err(StoreError::NoPath)
        },
        tx,
    );
    handle.send(create(user("q"), vec![]));
    let started = Instant::now();
    handle.shutdown(Duration::from_millis(150));
    // The stuck opener sleeps 30 s; giving up well before that is the point.
    assert!(started.elapsed() < Duration::from_secs(10));
}

fn long(c: &str, n: usize) -> String {
    c.repeat(n)
}

#[test]
fn a_multibyte_title_is_cut_at_80_characters() {
    for glyph in ["é", "😀"] {
        let (_dir, mut worker, conn) = fixture();
        let id = created_id(worker.handle(create(user(&long(glyph, 200)), vec![])));
        let title: String = conn
            .query_row("SELECT title FROM conversations WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(title.chars().count(), 80, "glyph {glyph}");
        assert_eq!(title, long(glyph, 80));
    }
}

#[test]
fn a_multibyte_error_reason_is_cut_at_exactly_the_bound() {
    for glyph in ["é", "😀"] {
        let reason = bounded_error(&long(glyph, 400));
        assert_eq!(reason.chars().count(), ERROR_MAX, "glyph {glyph}");
        assert_eq!(ERROR_MAX, 120);
    }
}

#[test]
fn the_title_is_the_first_non_empty_line() {
    assert_eq!(title_of("\n\n  \n  hello world \nsecond"), "hello world");
    assert_eq!(title_of("first\nsecond"), "first");
}

#[test]
fn a_message_without_text_is_untitled() {
    assert_eq!(title_of(""), "(untitled)");
    assert_eq!(title_of(" \n\t\n"), "(untitled)");
}

#[test]
fn a_panicking_opener_still_gets_a_reply_and_shutdown_returns() {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = spawn(|| panic!("opener blew up"), tx);
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Unavailable { reason, .. }) = rx.blocking_recv() else {
        panic!("no Unavailable reply");
    };
    assert!(reason.chars().count() <= ERROR_MAX);
    // The store is unusable from now on, but the thread keeps answering.
    handle.send(create(user("again"), vec![]));
    assert!(matches!(
        rx.blocking_recv(),
        Some(StoreReply::Unavailable { .. })
    ));
    let started = Instant::now();
    handle.shutdown(Duration::from_secs(2));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_panicking_append_replies_failed_and_marks_the_store_unusable() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    let reply = worker.guarded_with(append(id, user("boom")), |_, _| panic!("handler bug"));
    assert!(matches!(
        reply,
        Some(StoreReply::Failed { notify: true, .. })
    ));
    let after = worker.guarded(create(user("next"), vec![]));
    assert!(matches!(after, Some(StoreReply::Unavailable { .. })));
    assert!(worker.guarded(append(id, user("late"))).is_none());
}

#[test]
fn a_panicking_create_replies_unavailable_with_a_bounded_reason() {
    let (_dir, mut worker, _conn) = fixture();
    let payload = long("x\n", 500);
    let reply = worker.guarded_with(create(user("q"), vec![]), |_, _| panic!("{payload}"));
    let Some(StoreReply::Unavailable { reason, .. }) = reply else {
        panic!("expected Unavailable, got {reply:?}");
    };
    assert!(reason.chars().count() <= ERROR_MAX);
    assert!(!reason.contains('\n'));
}

#[test]
fn a_handle_without_a_thread_answers_unavailable_to_a_create() {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = spawn_with(
        |_| Err(std::io::Error::other("no threads left")),
        || Err(StoreError::NoPath),
        tx,
    );
    handle.send(append(1, user("silent")));
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Unavailable { pane: p, reason }) = rx.blocking_recv() else {
        panic!("no Unavailable reply");
    };
    assert_eq!(p, pane());
    assert!(reason.chars().count() <= ERROR_MAX);
    assert!(rx.try_recv().is_err(), "the append must stay silent");
    handle.shutdown(Duration::from_millis(200));
}

// ---- memory links (8.3) ----------------------------------------------------

const SESSION_A: &str = "lazarobox-00112233445566778899aabbccddeeff";
const SESSION_B: &str = "lazarobox-ffeeddccbbaa99887766554433221100";

fn link_session(conversation: i64, session_id: &str) -> StoreCmd {
    StoreCmd::LinkSession {
        pane: pane(),
        conversation,
        session_id: session_id.into(),
        project: "proj".into(),
        replace: false,
    }
}

fn link_note(conversation: i64, topic_key: &str, observation_id: i64, title: &str) -> StoreCmd {
    StoreCmd::LinkNote {
        pane: pane(),
        conversation,
        project: "proj".into(),
        topic_key: topic_key.into(),
        observation_id,
        title: title.into(),
    }
}

fn session_of(reply: Option<StoreReply>) -> String {
    match reply {
        Some(StoreReply::SessionLinked {
            pane: from,
            session_id,
            ..
        }) => {
            assert_eq!(from, pane());
            session_id
        }
        other => panic!("expected SessionLinked, got {other:?}"),
    }
}

/// `(observation_id, conversation_id, title)` of a note row.
fn note(conn: &Connection, topic_key: &str) -> Vec<(i64, i64, String)> {
    let mut stmt = conn
        .prepare(
            "SELECT observation_id, conversation_id, title FROM memory_notes
             WHERE project = 'proj' AND topic_key = ?1",
        )
        .unwrap();
    stmt.query_map([topic_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_session_link_stores_the_id_and_the_project() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    assert_eq!(
        session_of(worker.handle(link_session(id, SESSION_A))),
        SESSION_A
    );
    let row: (String, String) = conn
        .query_row(
            "SELECT session_id, project FROM memory_sessions WHERE conversation_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (SESSION_A.to_owned(), "proj".to_owned()));
}

#[test]
fn the_same_session_id_is_returned_on_resume() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    session_of(worker.handle(link_session(id, SESSION_A)));
    // A resumed conversation proposes a fresh id and gets the stored one.
    assert_eq!(
        session_of(worker.handle(link_session(id, SESSION_B))),
        SESSION_A
    );
    assert_eq!(count(&conn, "memory_sessions"), 1);
}

#[test]
fn a_resume_returns_the_stored_project_even_when_another_was_proposed() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    session_of(worker.handle(link_session(id, SESSION_A)));
    // The caller may resume from another directory: engram rejects a project
    // that differs from the registered one, so the stored pair wins.
    let reply = worker.handle(StoreCmd::LinkSession {
        pane: pane(),
        conversation: id,
        session_id: SESSION_B.into(),
        project: "other".into(),
        replace: false,
    });
    let Some(StoreReply::SessionLinked {
        session_id,
        project,
        ..
    }) = reply
    else {
        panic!("expected SessionLinked, got {reply:?}");
    };
    assert_eq!((session_id.as_str(), project.as_str()), (SESSION_A, "proj"));
}

// A folder change moves the conversation to another project: the new pair
// replaces the stored one (engram rejects a session under another project).
#[test]
fn a_replacing_link_overwrites_the_stored_pair() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    session_of(worker.handle(link_session(id, SESSION_A)));
    let reply = worker.handle(StoreCmd::LinkSession {
        pane: pane(),
        conversation: id,
        session_id: SESSION_B.into(),
        project: "other".into(),
        replace: true,
    });
    let Some(StoreReply::SessionLinked {
        session_id,
        project,
        ..
    }) = reply
    else {
        panic!("expected SessionLinked, got {reply:?}");
    };
    assert_eq!(
        (session_id.as_str(), project.as_str()),
        (SESSION_B, "other")
    );
    assert_eq!(count(&conn, "memory_sessions"), 1);
}

// A replacing link must never delete the row of ANOTHER conversation that
// holds the same (UNIQUE) session id: it fails and both rows stay.
#[test]
fn a_replacing_link_leaves_another_conversations_row_alone() {
    let (_dir, mut worker, conn) = fixture();
    let first = created_id(worker.handle(create(user("one"), vec![])));
    let second = created_id(worker.handle(create(user("two"), vec![])));
    session_of(worker.handle(link_session(first, SESSION_A)));
    session_of(worker.handle(link_session(second, SESSION_B)));
    let reply = worker.handle(StoreCmd::LinkSession {
        pane: pane(),
        conversation: second,
        session_id: SESSION_A.into(),
        project: "other".into(),
        replace: true,
    });
    assert!(
        matches!(reply, Some(StoreReply::LinkFailed { .. })),
        "{reply:?}"
    );
    assert_eq!(count(&conn, "memory_sessions"), 2);
    assert_eq!(
        session_of(worker.handle(link_session(first, SESSION_B))),
        SESSION_A
    );
}

#[test]
fn a_session_id_that_is_not_ours_is_not_stored() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    for bad in [
        "",
        "lazarobox-ABCDEF",
        "other-00112233445566778899aabbccddeeff",
        "lazarobox-00112233445566778899aabbccddeeffaa",
        "lazarobox-0011223344556677 899aabbccddeeff",
    ] {
        assert_eq!(
            worker.handle(link_session(id, bad)),
            Some(StoreReply::LinkFailed {
                pane: pane(),
                kind: LinkKind::Session
            }),
            "{bad:?}"
        );
    }
    assert_eq!(count(&conn, "memory_sessions"), 0);
}

#[test]
fn two_conversations_cannot_share_a_session_id() {
    let (_dir, mut worker, conn) = fixture();
    let a = created_id(worker.handle(create(user("a"), vec![])));
    let b = created_id(worker.handle(create(user("b"), vec![])));
    session_of(worker.handle(link_session(a, SESSION_A)));
    assert_eq!(
        worker.handle(link_session(b, SESSION_A)),
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Session
        })
    );
    assert_eq!(count(&conn, "memory_sessions"), 1);
}

#[test]
fn a_successful_note_link_sends_no_reply() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    assert!(
        worker
            .handle(link_note(id, "chat/decision/use-axum", 7, "Use Axum"))
            .is_none()
    );
    assert_eq!(
        note(&conn, "chat/decision/use-axum"),
        [(7, id, "Use Axum".to_owned())]
    );
}

#[test]
fn a_repeated_note_save_leaves_one_row() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    worker.handle(link_note(id, "chat/decision/use-axum", 7, "Use Axum"));
    worker.handle(link_note(id, "chat/decision/use-axum", 7, "Use Axum v2"));
    assert_eq!(count(&conn, "memory_notes"), 1);
    assert_eq!(
        note(&conn, "chat/decision/use-axum"),
        [(7, id, "Use Axum v2".to_owned())]
    );
}

#[test]
fn a_second_conversation_saving_the_same_note_repoints_the_row() {
    let (_dir, mut worker, conn) = fixture();
    let a = created_id(worker.handle(create(user("a"), vec![])));
    let b = created_id(worker.handle(create(user("b"), vec![])));
    worker.handle(link_note(a, "chat/decision/use-axum", 7, "Use Axum"));
    worker.handle(link_note(b, "chat/decision/use-axum", 7, "Use Axum"));
    assert_eq!(count(&conn, "memory_notes"), 1);
    assert_eq!(
        note(&conn, "chat/decision/use-axum"),
        [(7, b, "Use Axum".to_owned())]
    );
}

#[test]
fn another_project_with_the_same_topic_key_is_another_row() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    worker.handle(link_note(id, "chat/decision/x", 7, "X"));
    let other = StoreCmd::LinkNote {
        pane: pane(),
        conversation: id,
        project: "other".into(),
        topic_key: "chat/decision/x".into(),
        observation_id: 8,
        title: "X".into(),
    };
    worker.handle(other);
    assert_eq!(count(&conn, "memory_notes"), 2);
}

#[test]
fn a_note_title_is_clean_and_cut_to_120_characters() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    let title = format!("a\u{1b}[31mb {}", "x".repeat(300));
    worker.handle(link_note(id, "chat/decision/t", 7, &title));
    let stored = &note(&conn, "chat/decision/t")[0].2;
    assert!(!stored.contains('\u{1b}'), "{stored:?}");
    assert!(stored.chars().count() <= 120, "{}", stored.chars().count());
    assert!(stored.starts_with("a"));
}

#[test]
fn no_note_content_reaches_the_database_or_its_side_files() {
    let (dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    // The commands carry ids and a title only; the body of the note never
    // enters the store, whatever the title is cut from.
    session_of(worker.handle(link_session(id, SESSION_A)));
    worker.handle(link_note(id, "chat/decision/use-axum", 7, "Use Axum"));
    drop(conn);
    let db = db_path(&dir);
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = db.as_os_str().to_owned();
        name.push(suffix);
        let bytes = fs::read(PathBuf::from(name)).unwrap_or_default();
        assert!(
            !bytes.windows(11).any(|w| w == b"SECRET-BODY"),
            "{suffix:?} holds the body"
        );
    }
    let linked: i64 = Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_notes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(linked, 1);
}

#[test]
fn a_failed_note_link_reports_and_undoes_nothing() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    worker.handle(link_note(id, "chat/decision/kept", 7, "Kept"));
    // No such conversation: the foreign key refuses the row.
    let reply = worker.handle(link_note(9_999, "chat/decision/ghost", 8, "Ghost"));
    assert_eq!(
        reply,
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Note
        })
    );
    assert_eq!(count(&conn, "memory_notes"), 1);
    assert_eq!(count(&conn, "conversations"), 1);
    assert_eq!(rows(&conn, id).len(), 1, "the messages are intact");
    // A write failure of a link is not the history failing: the next append
    // still notifies on its own first failure.
    assert!(worker.handle(append(id, user("more"))).is_none());
}

#[test]
fn links_on_an_unusable_store_report_a_link_failure() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    fs::write(&db, vec![7u8; 4096]).unwrap();
    let mut worker = worker_at(&db);
    assert_eq!(
        worker.handle(link_session(1, SESSION_A)),
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Session
        })
    );
    assert_eq!(
        worker.handle(link_note(1, "chat/decision/x", 7, "X")),
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Note
        })
    );
}

#[test]
fn a_panicking_link_replies_with_a_link_failure() {
    let (_dir, mut worker, _conn) = fixture();
    let reply = worker.guarded_with(link_note(1, "chat/decision/x", 7, "X"), |_, _| {
        panic!("handler bug")
    });
    assert_eq!(
        reply,
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Note
        })
    );
    let reply = worker.guarded_with(link_session(1, SESSION_A), |_, _| panic!("handler bug"));
    assert_eq!(
        reply,
        Some(StoreReply::LinkFailed {
            pane: pane(),
            kind: LinkKind::Session
        })
    );
}

#[test]
fn a_panicking_link_keeps_the_store_usable() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    for cmd in [
        link_session(id, SESSION_A),
        link_note(id, "chat/decision/x", 7, "X"),
    ] {
        // The panic hits inside an open transaction, as a bug in a link would.
        let reply = worker.guarded_with(cmd, |w, _| {
            let conn = w.conn().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT INTO memory_sessions VALUES (?1, ?2, 'proj')",
                (id, SESSION_A),
            )
            .unwrap();
            panic!("handler bug")
        });
        assert!(matches!(reply, Some(StoreReply::LinkFailed { .. })));
    }
    // Read from a separate connection: the write was rolled back.
    assert_eq!(count(&conn, "memory_sessions"), 0);
    // History stays available: the next Create and Append succeed.
    let again = created_id(worker.guarded(create(user("still here"), vec![])));
    assert!(worker.guarded(append(again, user("more"))).is_none());
    assert_eq!(rows(&conn, again).len(), 2);
}

#[test]
fn a_link_panic_that_leaves_a_transaction_open_marks_the_store_unusable() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    let reply = worker.guarded_with(link_note(id, "chat/decision/x", 7, "X"), |w, _| {
        w.conn().unwrap().execute_batch("BEGIN").unwrap();
        panic!("handler bug")
    });
    assert!(matches!(reply, Some(StoreReply::LinkFailed { .. })));
    let after = worker.guarded(create(user("next"), vec![]));
    assert!(matches!(after, Some(StoreReply::Unavailable { .. })));
}

#[test]
fn links_travel_through_the_store_thread_in_order() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, mut rx) = mpsc::channel(8);
    let handle = {
        let db = db.clone();
        spawn(move || open_as(&db, me()), tx)
    };
    handle.send(create(user("q"), vec![]));
    let Some(StoreReply::Created { conversation, .. }) = rx.blocking_recv() else {
        panic!("no Created");
    };
    handle.send(link_session(conversation, SESSION_A));
    handle.send(link_note(conversation, "chat/decision/x", 7, "X"));
    assert_eq!(session_of(rx.blocking_recv()), SESSION_A);
    handle.shutdown(Duration::from_secs(2));
    let conn = Connection::open(&db).unwrap();
    assert_eq!(count(&conn, "memory_notes"), 1);
}

// ---- eviction counts notes (8.5) -------------------------------------------

fn seed_notes(conn: &Connection, conversation: i64, n: usize) {
    for i in 0..n {
        conn.execute(
            "INSERT INTO memory_notes VALUES ('proj', ?1, ?2, ?3, 't')",
            (
                format!("chat/decision/c{conversation}-n{i}"),
                i as i64,
                conversation,
            ),
        )
        .unwrap();
    }
}

fn notes_of(reply: Option<StoreReply>) -> u32 {
    match reply {
        Some(StoreReply::Created { evicted_notes, .. }) => evicted_notes,
        other => panic!("expected Created, got {other:?}"),
    }
}

#[test]
fn eviction_counts_the_notes_of_the_evicted_conversation_and_removes_them() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    seed_notes(&conn, 1_000, 3);
    seed_notes(&conn, 1_001, 2); // survives, so it is not counted
    conn.execute(
        "INSERT INTO memory_sessions VALUES (1000, ?1, 'proj')",
        [SESSION_A],
    )
    .unwrap();

    let reply = worker.handle(create(user("new"), vec![]));
    assert!(matches!(
        reply,
        Some(StoreReply::Created { evicted: true, .. })
    ));
    assert_eq!(notes_of(reply), 3);
    assert!(!exists(&conn, 1_000));
    assert_eq!(count(&conn, "memory_notes"), 2, "only the survivor's rows");
    assert_eq!(count(&conn, "memory_sessions"), 0);
}

#[test]
fn one_note_counts_as_one() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    seed_notes(&conn, 1_000, 1);
    assert_eq!(notes_of(worker.handle(create(user("new"), vec![]))), 1);
}

#[test]
fn an_evicted_conversation_without_notes_counts_zero() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    seed_notes(&conn, 1_005, 4);
    let reply = worker.handle(create(user("new"), vec![]));
    assert!(matches!(
        reply,
        Some(StoreReply::Created { evicted: true, .. })
    ));
    assert_eq!(notes_of(reply), 0);
}

#[test]
fn below_the_limit_the_count_is_zero_and_no_note_goes() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 199);
    seed_notes(&conn, 1_000, 2);
    assert_eq!(notes_of(worker.handle(create(user("new"), vec![]))), 0);
    assert_eq!(count(&conn, "memory_notes"), 2);
}

#[test]
fn a_trim_over_the_limit_sums_the_notes_of_every_evicted_conversation() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 205);
    seed_notes(&conn, 1_000, 2);
    seed_notes(&conn, 1_003, 1);
    seed_notes(&conn, 1_006, 5); // the first to survive
    assert_eq!(notes_of(worker.handle(create(user("new"), vec![]))), 3);
    assert_eq!(count(&conn, "memory_notes"), 5);
}

#[test]
fn the_notes_of_an_open_conversation_are_not_counted() {
    let (_dir, mut worker, conn) = fixture();
    seed(&conn, 200);
    seed_notes(&conn, 1_000, 3); // open, so skipped
    seed_notes(&conn, 1_001, 2); // evicted instead
    assert_eq!(notes_of(worker.handle(create(user("new"), vec![1_000]))), 2);
    assert_eq!(count(&conn, "memory_notes"), 3);
}

// ---- list, resume, delete (ai-chat C9) ---------------------------------------

use crate::core::ai::chat::{
    Msg,
    store::{ConvRow, FIRST_MAX, NoteRow},
};

fn list() -> StoreCmd {
    StoreCmd::List {
        pane: pane(),
        origin: None,
    }
}

fn list_from(origin: &Path) -> StoreCmd {
    StoreCmd::List {
        pane: pane(),
        origin: Some(origin.to_path_buf()),
    }
}

fn listed(reply: Option<StoreReply>) -> Vec<ConvRow> {
    match reply {
        Some(StoreReply::Listed {
            pane: from, rows, ..
        }) => {
            assert_eq!(from, pane());
            rows
        }
        other => panic!("expected Listed, got {other:?}"),
    }
}

fn resume(conversation: i64) -> StoreCmd {
    StoreCmd::Resume {
        pane: pane(),
        conversation,
    }
}

fn delete(conversation: i64) -> StoreCmd {
    StoreCmd::Delete {
        pane: pane(),
        conversation,
    }
}

#[test]
fn the_list_is_newest_activity_first_with_the_first_user_message() {
    let (_dir, mut worker, conn) = fixture();
    let old = created_id(worker.handle(create(user("older question"), vec![])));
    let new = created_id(worker.handle(StoreCmd::Create {
        pane: pane(),
        profile: "analyst".into(),
        tag: None,
        extras: vec![],
        first: user("newer\nquestion"),
        origin: None,
        folder: None,
        open: vec![],
    }));
    worker.handle(append(old, reply_msg("an answer", MsgStatus::Complete)));
    conn.execute(
        "UPDATE conversations SET updated_at = 5000 WHERE id = ?1",
        [old],
    )
    .unwrap();
    conn.execute(
        "UPDATE conversations SET updated_at = 4000 WHERE id = ?1",
        [new],
    )
    .unwrap();
    let rows = listed(worker.handle(list()));
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].id, rows[0].updated_at, rows[0].profile.as_str()),
        (old, 5000, "programmer")
    );
    assert_eq!(rows[0].tag.as_deref(), Some("proj"));
    // The first message of the conversation is the user's, not the answer.
    assert_eq!(rows[0].first, "older question");
    assert_eq!(
        (rows[1].id, rows[1].tag.clone(), rows[1].first.as_str()),
        (new, None, "newer\nquestion")
    );
}

#[test]
fn equal_activity_lists_the_higher_id_first() {
    let (_dir, mut worker, conn) = fixture();
    let a = created_id(worker.handle(create(user("a"), vec![])));
    let b = created_id(worker.handle(create(user("b"), vec![])));
    conn.execute("UPDATE conversations SET updated_at = 7", [])
        .unwrap();
    let ids: Vec<i64> = listed(worker.handle(list())).iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![b, a]);
}

#[test]
fn a_long_first_message_is_cut_in_the_list() {
    let (_dir, mut worker, _conn) = fixture();
    created_id(worker.handle(create(user(&"é".repeat(FIRST_MAX + 50)), vec![])));
    let rows = listed(worker.handle(list()));
    assert_eq!(rows[0].first.chars().count(), FIRST_MAX);
}

#[test]
fn an_empty_store_lists_nothing() {
    let (_dir, mut worker, _conn) = fixture();
    assert_eq!(listed(worker.handle(list())), Vec::new());
}

#[test]
fn an_unusable_store_answers_unavailable_to_a_list() {
    let reply = run_once(None, list());
    assert_unavailable(reply);
}

#[test]
fn a_resume_returns_the_messages_in_order_with_their_status() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(append(id, reply_msg("full", MsgStatus::Complete)));
    worker.handle(append(id, user("q2")));
    worker.handle(append(id, reply_msg("Hel", MsgStatus::Cancelled)));
    let Some(StoreReply::Resumed {
        pane: from,
        conversation,
        profile,
        tag,
        messages,
        ..
    }) = worker.handle(resume(id))
    else {
        panic!("expected Resumed");
    };
    assert_eq!((from, conversation), (pane(), id));
    assert_eq!(
        (profile.as_str(), tag.as_deref()),
        ("programmer", Some("proj"))
    );
    let got: Vec<(Role, &str, MsgStatus)> = messages
        .iter()
        .map(|m: &Msg| (m.role, m.text.as_str(), m.status))
        .collect();
    assert_eq!(
        got,
        vec![
            (Role::User, "q", MsgStatus::Complete),
            (Role::Assistant, "full", MsgStatus::Complete),
            (Role::User, "q2", MsgStatus::Complete),
            (Role::Assistant, "Hel", MsgStatus::Cancelled),
        ]
    );
}

// Spec (Resume): a resumed conversation reuses the engram pair its notes were
// written under, read with the conversation and never written by the resume.
#[test]
fn a_resume_returns_the_stored_session_pair() {
    let (_dir, mut worker, conn) = fixture();
    let linked = created_id(worker.handle(create(user("linked"), vec![])));
    let plain = created_id(worker.handle(create(user("plain"), vec![])));
    session_of(worker.handle(link_session(linked, SESSION_A)));
    let before = count(&conn, "memory_sessions");
    let session = |reply: Option<StoreReply>| match reply {
        Some(StoreReply::Resumed { session, .. }) => session,
        other => panic!("expected Resumed, got {other:?}"),
    };
    assert_eq!(
        session(worker.handle(resume(linked))),
        Some((SESSION_A.to_owned(), "proj".to_owned()))
    );
    assert_eq!(session(worker.handle(resume(plain))), None);
    assert_eq!(count(&conn, "memory_sessions"), before, "a read only");
}

#[test]
fn resuming_a_missing_conversation_fails() {
    let (_dir, mut worker, _conn) = fixture();
    assert_eq!(
        worker.handle(resume(424_242)),
        Some(StoreReply::ResumeFailed { pane: pane() })
    );
}

#[test]
fn a_delete_removes_the_conversation_and_everything_that_hangs_from_it() {
    let (_dir, mut worker, conn) = fixture();
    let keep = created_id(worker.handle(create(user("keep"), vec![])));
    let id = created_id(worker.handle(create(user("gone"), vec![])));
    worker.handle(append(id, reply_msg("answer", MsgStatus::Complete)));
    session_of(worker.handle(link_session(id, SESSION_A)));
    worker.handle(link_note(id, "decision/a", 11, "A"));
    worker.handle(link_note(keep, "decision/b", 12, "B"));
    let reply = worker.handle(delete(id));
    // The note rows come back before the cascade removes them.
    assert_eq!(
        reply,
        Some(StoreReply::Deleted {
            pane: pane(),
            conversation: id,
            notes: vec![NoteRow {
                project: "proj".into(),
                observation_id: 11,
                topic_key: "decision/a".into(),
            }],
        })
    );
    assert!(!exists(&conn, id));
    assert!(exists(&conn, keep));
    assert_eq!(count(&conn, "messages"), 1);
    assert_eq!(count(&conn, "tags"), 1);
    assert_eq!(count(&conn, "memory_sessions"), 0);
    assert_eq!(count(&conn, "memory_notes"), 1);
}

// Spec (Delete): the prompt offers `its N notes`, so the list carries the
// count of each conversation's note links.
#[test]
fn the_list_counts_the_note_links_of_each_conversation() {
    let (_dir, mut worker, _conn) = fixture();
    let none = created_id(worker.handle(create(user("none"), vec![])));
    let three = created_id(worker.handle(create(user("three"), vec![])));
    let one = created_id(worker.handle(create(user("one"), vec![])));
    for (n, topic) in ["decision/a", "decision/b", "bugfix/c"].iter().enumerate() {
        worker.handle(link_note(three, topic, 20 + n as i64, "T"));
    }
    worker.handle(link_note(one, "pattern/d", 30, "D"));
    let rows = listed(worker.handle(list()));
    let notes = |id: i64| rows.iter().find(|r| r.id == id).map(|r| r.notes);
    assert_eq!(
        (notes(none), notes(three), notes(one)),
        (Some(0), Some(3), Some(1))
    );
}

// A note re-pointed to another conversation belongs to the one that wrote it
// last, so the older one no longer counts it.
#[test]
fn a_re_pointed_note_counts_for_its_last_conversation_only() {
    let (_dir, mut worker, _conn) = fixture();
    let first = created_id(worker.handle(create(user("first"), vec![])));
    let second = created_id(worker.handle(create(user("second"), vec![])));
    worker.handle(link_note(first, "decision/x", 41, "X"));
    worker.handle(link_note(second, "decision/x", 41, "X"));
    let rows = listed(worker.handle(list()));
    let notes = |id: i64| rows.iter().find(|r| r.id == id).map(|r| r.notes);
    assert_eq!((notes(first), notes(second)), (Some(0), Some(1)));
}

// Spec (Delete failure): nothing is returned for a delete that did not happen,
// so the app has no rows to send a request for.
#[test]
fn a_failed_delete_returns_no_note_rows() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("x"), vec![])));
    worker.handle(link_note(id, "decision/a", 11, "A"));
    conn.execute_batch(
        "CREATE TRIGGER no_deletes BEFORE DELETE ON conversations
         BEGIN SELECT RAISE(ABORT, 'disk on fire'); END;",
    )
    .unwrap();
    assert_eq!(
        worker.handle(delete(id)),
        Some(StoreReply::DeleteFailed { pane: pane() })
    );
    assert_eq!(count(&conn, "memory_notes"), 1, "the link stays too");
}

#[test]
fn a_delete_without_notes_returns_none() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("x"), vec![])));
    let Some(StoreReply::Deleted { notes, .. }) = worker.handle(delete(id)) else {
        panic!("expected Deleted");
    };
    assert_eq!(notes, Vec::new());
}

#[test]
fn deleting_a_missing_conversation_fails() {
    let (_dir, mut worker, _conn) = fixture();
    assert_eq!(
        worker.handle(delete(424_242)),
        Some(StoreReply::DeleteFailed { pane: pane() })
    );
}

#[test]
fn a_failing_delete_keeps_the_conversation() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("x"), vec![])));
    conn.execute_batch(
        "CREATE TRIGGER no_deletes BEFORE DELETE ON conversations
         BEGIN SELECT RAISE(ABORT, 'disk on fire'); END;",
    )
    .unwrap();
    assert_eq!(
        worker.handle(delete(id)),
        Some(StoreReply::DeleteFailed { pane: pane() })
    );
    assert!(exists(&conn, id));
    assert_eq!(count(&conn, "messages"), 1);
}

// Spec: Deleted text is gone from the file.
#[test]
fn deleted_text_is_gone_from_the_file() {
    let (dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("ZZ-MARKER-ZZ"), vec![])));
    worker.handle(append(id, reply_msg("ZZ-MARKER-ZZ", MsgStatus::Complete)));
    let has = |p: &Path| {
        fs::read(p)
            .unwrap_or_default()
            .windows(12)
            .any(|w| w == b"ZZ-MARKER-ZZ")
    };
    let db = db_path(&dir);
    assert!(has(&db), "the marker is in the file before the delete");
    worker.handle(delete(id));
    assert!(!has(&db));
    let mut journal = db.as_os_str().to_owned();
    journal.push("-journal");
    assert!(!has(Path::new(&journal)));
}

#[test]
fn a_handle_without_a_thread_answers_every_history_read() {
    let (tx, mut rx) = mpsc::channel(8);
    let handle = spawn_with(
        |_| Err(std::io::Error::other("no threads left")),
        || Err(StoreError::NoPath),
        tx,
    );
    handle.send(list());
    handle.send(resume(1));
    handle.send(delete(1));
    assert!(matches!(
        rx.blocking_recv(),
        Some(StoreReply::Unavailable { .. })
    ));
    assert_eq!(
        rx.blocking_recv(),
        Some(StoreReply::ResumeFailed { pane: pane() })
    );
    assert_eq!(
        rx.blocking_recv(),
        Some(StoreReply::DeleteFailed { pane: pane() })
    );
    handle.shutdown(Duration::from_millis(200));
}

#[test]
fn a_panicking_history_command_still_gets_its_reply() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    // A delete or a resume that panics fails without taking the history down.
    let reply = worker.guarded_with(delete(id), |_, _| panic!("handler bug"));
    assert_eq!(reply, Some(StoreReply::DeleteFailed { pane: pane() }));
    let reply = worker.guarded_with(resume(id), |_, _| panic!("handler bug"));
    assert_eq!(reply, Some(StoreReply::ResumeFailed { pane: pane() }));
    assert!(exists(&conn, id));
    assert_eq!(listed(worker.guarded(list())).len(), 1);
    // A list that panics leaves the store unusable, like a create.
    let reply = worker.guarded_with(list(), |_, _| panic!("handler bug"));
    assert!(matches!(reply, Some(StoreReply::Unavailable { .. })));
}

// The project tag is resolved here, off the UI thread, from the origin cwd.
#[test]
fn the_list_carries_the_project_tag_of_the_origin() {
    let (dir, mut worker, _conn) = fixture();
    let proj = dir.path().join("proj");
    fs::create_dir_all(proj.join(".git")).unwrap();
    fs::create_dir_all(proj.join("src")).unwrap();
    let reply = worker.handle(list_from(&proj.join("src")));
    let Some(StoreReply::Listed { tag, .. }) = reply else {
        panic!("expected Listed, got {reply:?}");
    };
    assert_eq!(tag.as_deref(), Some("proj"));
}

#[test]
fn an_unknown_or_vanished_origin_lists_without_a_tag() {
    let (dir, mut worker, _conn) = fixture();
    for cmd in [list(), list_from(&dir.path().join("gone"))] {
        let reply = worker.handle(cmd);
        assert!(
            matches!(reply, Some(StoreReply::Listed { tag: None, .. })),
            "{reply:?}"
        );
    }
}

// A read that fails leaves the pane attached to the store.
#[test]
fn a_list_that_fails_to_read_is_not_an_unavailable_store() {
    let (dir, mut worker, conn) = fixture();
    conn.execute_batch("DROP TABLE tags").unwrap();
    let origin = dir.path().join("work");
    fs::create_dir_all(&origin).unwrap();
    let reply = worker.handle(list_from(&origin));
    assert_eq!(
        reply,
        Some(StoreReply::ListFailed {
            pane: pane(),
            tag: Some("work".into()),
        })
    );
}

// A conversation created before the list answered has no tag yet: the store
// thread resolves it from the origin the pane sent.
#[test]
fn a_create_without_a_tag_resolves_it_from_the_origin() {
    let (dir, mut worker, conn) = fixture();
    let proj = dir.path().join("proj");
    fs::create_dir_all(proj.join(".git")).unwrap();
    let cmd = |tag: Option<&str>, origin: Option<PathBuf>| StoreCmd::Create {
        pane: pane(),
        profile: "programmer".into(),
        tag: tag.map(str::to_owned),
        extras: vec![],
        first: user("hi"),
        origin,
        folder: None,
        open: vec![],
    };
    let id = created_id(worker.handle(cmd(None, Some(proj.clone()))));
    let tag = |id: i64| -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT tag FROM tags WHERE conversation_id = ?1 AND is_project = 1")
            .unwrap();
        stmt.query_map([id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(tag(id), vec!["proj".to_owned()]);
    // A tag the pane knows wins over the origin.
    let id = created_id(worker.handle(cmd(Some("client"), Some(proj))));
    assert_eq!(tag(id), vec!["client".to_owned()]);
    // No tag and no origin: no tag row.
    let id = created_id(worker.handle(cmd(None, None)));
    assert_eq!(tag(id), Vec::<String>::new());
}

#[test]
fn a_deleted_conversation_is_forgotten_by_its_pane() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert!(matches!(
        worker.handle(delete(id)),
        Some(StoreReply::Deleted { .. })
    ));
    // The map no longer points the pane at a conversation that is gone: the
    // append is dropped quietly instead of failing.
    assert_eq!(
        worker.handle(append_for_pane(reply_msg("A", MsgStatus::Complete))),
        None
    );
    assert_eq!(count(&conn, "messages"), 0);
}

// ---- tags (10.5) -----------------------------------------------------------

fn set_tags(conversation: Option<i64>, tags: Tags) -> StoreCmd {
    StoreCmd::SetTags {
        pane: pane(),
        conversation,
        tags,
    }
}

/// `(tag, is_project)` of a conversation, project first, then by name.
fn tag_rows(conn: &Connection, id: i64) -> Vec<(String, i64)> {
    let mut stmt = conn
        .prepare(
            "SELECT tag, is_project FROM tags WHERE conversation_id = ?1
             ORDER BY is_project DESC, tag",
        )
        .unwrap();
    stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn updated_at(conn: &Connection, id: i64) -> i64 {
    conn.query_row(
        "SELECT updated_at FROM conversations WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn set_tags_replaces_the_project_tag_and_the_extras() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    let tags = Tags::parse("client-a, sql, etl");
    let reply = worker.handle(set_tags(Some(id), tags.clone()));
    assert_eq!(
        reply,
        Some(StoreReply::TagsSaved {
            pane: pane(),
            conversation: id,
            tags,
            updated_at: updated_at(&conn, id),
        })
    );
    assert_eq!(
        tag_rows(&conn, id),
        vec![("client-a".into(), 1), ("etl".into(), 0), ("sql".into(), 0)]
    );
}

#[test]
fn set_tags_with_nothing_removes_every_tag() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(set_tags(Some(id), Tags::parse("proj,a")));
    worker.handle(set_tags(Some(id), Tags::default()));
    assert_eq!(tag_rows(&conn, id), vec![]);
}

#[test]
fn set_tags_updates_the_last_activity() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    conn.execute(
        "UPDATE conversations SET updated_at = 5 WHERE id = ?1",
        [id],
    )
    .unwrap();
    let reply = worker.handle(set_tags(Some(id), Tags::parse("proj")));
    assert!(updated_at(&conn, id) > 5);
    // The reply carries the stamp the row got.
    let Some(StoreReply::TagsSaved {
        updated_at: stamp, ..
    }) = reply
    else {
        panic!("expected TagsSaved");
    };
    assert_eq!(stamp, updated_at(&conn, id));
}

#[test]
fn set_tags_normalizes_what_it_stores() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    // Built by hand, bypassing the parse: the thread cleans again.
    let raw = Tags {
        project: Some(" proj ".into()),
        extras: vec!["SQL".into(), "sql".into(), "a,b".into(), "".into()],
    };
    let Some(StoreReply::TagsSaved { tags, .. }) = worker.handle(set_tags(Some(id), raw)) else {
        panic!("expected TagsSaved");
    };
    assert_eq!(tags, Tags::parse("proj, SQL, a_b"));
    assert_eq!(
        tag_rows(&conn, id),
        vec![("proj".into(), 1), ("SQL".into(), 0), ("a_b".into(), 0)]
    );
}

#[test]
fn set_tags_is_all_or_nothing() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    // A trigger makes the second insert fail: the old tags must survive.
    conn.execute_batch(
        "CREATE TRIGGER no_boom BEFORE INSERT ON tags WHEN NEW.tag = 'boom'
         BEGIN SELECT RAISE(ABORT, 'no'); END;",
    )
    .unwrap();
    let reply = worker.handle(set_tags(Some(id), Tags::parse("new,boom")));
    assert_eq!(reply, Some(StoreReply::TagsFailed { pane: pane() }));
    assert_eq!(tag_rows(&conn, id), vec![("proj".into(), 1)]);
}

#[test]
fn set_tags_on_a_missing_conversation_fails_and_stores_nothing() {
    let (_dir, mut worker, conn) = fixture();
    let reply = worker.handle(set_tags(Some(777), Tags::parse("proj")));
    assert_eq!(reply, Some(StoreReply::TagsFailed { pane: pane() }));
    assert_eq!(count(&conn, "tags"), 0);
}

#[test]
fn set_tags_that_names_only_the_pane_lands_in_its_conversation() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    let reply = worker.handle(set_tags(None, Tags::parse("other")));
    assert!(
        matches!(reply, Some(StoreReply::TagsSaved { conversation, .. }) if conversation == id)
    );
    assert_eq!(tag_rows(&conn, id), vec![("other".into(), 1)]);
}

#[test]
fn set_tags_after_a_failed_create_is_dropped_silently() {
    // The pane never created a conversation (the fixture's probe is gone).
    let (_dir, mut worker, conn) = fixture();
    worker.created.clear();
    assert_eq!(worker.handle(set_tags(None, Tags::parse("x"))), None);
    assert_eq!(count(&conn, "tags"), 0);
}

#[test]
fn a_create_stores_the_extra_tags_after_the_project_tag() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(StoreCmd::Create {
        pane: pane(),
        profile: "analyst".into(),
        tag: Some("proj".into()),
        extras: vec!["sql".into(), "SQL".into(), "etl".into()],
        first: user("q"),
        origin: None,
        folder: None,
        open: vec![],
    }));
    assert_eq!(
        tag_rows(&conn, id),
        vec![("proj".into(), 1), ("etl".into(), 0), ("sql".into(), 0)]
    );
}

#[test]
fn the_list_and_the_resume_carry_the_extra_tags() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(set_tags(Some(id), Tags::parse("proj, b, a")));
    let rows = listed(worker.handle(list()));
    assert_eq!(rows[0].tag.as_deref(), Some("proj"));
    assert_eq!(rows[0].extras, ["a", "b"]);
    let Some(StoreReply::Resumed { tag, extras, .. }) = worker.handle(resume(id)) else {
        panic!("expected Resumed");
    };
    assert_eq!(tag.as_deref(), Some("proj"));
    assert_eq!(extras, ["a", "b"]);
}

#[test]
fn the_list_filter_sees_a_retagged_conversation() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(set_tags(Some(id), Tags::parse("client-a")));
    let rows = listed(worker.handle(list()));
    assert_eq!(rows[0].tag.as_deref(), Some("client-a"));
}

#[test]
fn a_panicking_set_tags_replies_failed_and_keeps_an_idle_store() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    let reply = worker.guarded_with(set_tags(Some(id), Tags::parse("x")), |_, _| {
        panic!("handler bug")
    });
    assert_eq!(reply, Some(StoreReply::TagsFailed { pane: pane() }));
    assert!(worker.guarded(create(user("next"), vec![])).is_some());
}

#[test]
fn a_set_tags_with_no_store_thread_is_answered_failed() {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = spawn_with(
        |_body| Err(io::Error::other("no thread")),
        || unreachable!(),
        tx,
    );
    handle.send(set_tags(Some(1), Tags::parse("x")));
    assert_eq!(
        rx.try_recv().unwrap(),
        StoreReply::TagsFailed { pane: pane() }
    );
}

// A failed `Create` must not leave the pane pointing at its earlier
// conversation: a later command that names only the pane would land there.
#[test]
fn a_failed_create_forgets_the_conversation_the_pane_had() {
    let (_dir, mut worker, conn) = fixture();
    let first = created_id(worker.handle(create(user("first"), vec![])));
    conn.execute_batch(
        "CREATE TRIGGER no_boom BEFORE INSERT ON conversations WHEN NEW.title = 'boom'
         BEGIN SELECT RAISE(ABORT, 'no'); END;",
    )
    .unwrap();
    let reply = worker.handle(create(user("boom"), vec![]));
    assert!(
        matches!(reply, Some(StoreReply::Failed { .. })),
        "{reply:?}"
    );
    assert_eq!(
        worker.handle(append_for_pane(reply_msg("late", MsgStatus::Complete))),
        None
    );
    assert_eq!(worker.handle(set_tags(None, Tags::parse("late"))), None);
    assert_eq!(rows(&conn, first).len(), 1, "nothing landed in the old one");
    assert_eq!(count(&conn, "tags"), 1, "the old conversation kept its tag");
}

// ---- the chat folder (chat-folder) -----------------------------------------

fn create_in(folder: &str) -> StoreCmd {
    StoreCmd::Create {
        pane: pane(),
        profile: "programmer".into(),
        tag: None,
        extras: vec![],
        first: user("q"),
        origin: None,
        folder: Some(PathBuf::from(folder)),
        open: vec![],
    }
}

fn set_folder(conversation: Option<i64>, folder: &str) -> StoreCmd {
    StoreCmd::SetFolder {
        pane: pane(),
        conversation,
        folder: PathBuf::from(folder),
    }
}

fn stored_folder(conn: &Connection, id: i64) -> Option<String> {
    conn.query_row(
        "SELECT folder FROM conversations WHERE id = ?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn create_stores_the_folder_and_a_conversation_without_one_reads_null() {
    let (_dir, mut worker, conn) = fixture();
    let with = created_id(worker.handle(create_in("/work/a")));
    let without = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(stored_folder(&conn, with).as_deref(), Some("/work/a"));
    assert_eq!(stored_folder(&conn, without), None);
}

#[test]
fn set_folder_replaces_the_folder_silently_and_bumps_the_activity() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create_in("/work/a")));
    conn.execute("UPDATE conversations SET updated_at = 1", [])
        .unwrap();
    assert_eq!(worker.handle(set_folder(Some(id), "/work/b")), None);
    assert_eq!(stored_folder(&conn, id).as_deref(), Some("/work/b"));
    assert!(updated_at(&conn, id) > 1);
}

#[test]
fn set_folder_without_an_id_resolves_the_conversation_of_the_pane() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create_in("/work/a")));
    assert_eq!(worker.handle(set_folder(None, "/work/c")), None);
    assert_eq!(stored_folder(&conn, id).as_deref(), Some("/work/c"));
}

#[test]
fn set_folder_for_a_conversation_that_is_gone_changes_nothing() {
    let (_dir, mut worker, conn) = fixture();
    assert_eq!(worker.handle(set_folder(Some(999), "/work/x")), None);
    assert_eq!(count(&conn, "conversations"), 0);
    assert_eq!(worker.handle(set_folder(None, "/work/x")), None);
}

fn recent(worker: &mut Worker, limit: usize) -> Vec<PathBuf> {
    match worker.handle(StoreCmd::RecentFolders {
        pane: pane(),
        limit,
    }) {
        Some(StoreReply::RecentFolders { folders, .. }) => folders,
        other => panic!("expected RecentFolders, got {other:?}"),
    }
}

fn stamp(conn: &Connection, id: i64, at: i64) {
    conn.execute(
        "UPDATE conversations SET updated_at = ?2 WHERE id = ?1",
        (id, at),
    )
    .unwrap();
}

#[test]
fn recent_folders_come_newest_first_each_once_and_skip_unset_ones() {
    let (_dir, mut worker, conn) = fixture();
    let a1 = created_id(worker.handle(create_in("/work/a")));
    let b = created_id(worker.handle(create_in("/work/b")));
    let a2 = created_id(worker.handle(create_in("/work/a")));
    let c = created_id(worker.handle(create_in("/work/c")));
    // The fixture's own conversation has no folder.
    for (id, at) in [(a1, 10), (b, 20), (a2, 30), (c, 25)] {
        stamp(&conn, id, at);
    }
    assert_eq!(
        recent(&mut worker, 12),
        ["/work/a", "/work/c", "/work/b"].map(PathBuf::from)
    );
}

#[test]
fn recent_folders_honor_the_limit() {
    let (_dir, mut worker, conn) = fixture();
    for (n, folder) in ["/w/1", "/w/2", "/w/3"].into_iter().enumerate() {
        let id = created_id(worker.handle(create_in(folder)));
        stamp(&conn, id, 100 + i64::try_from(n).unwrap());
    }
    assert_eq!(recent(&mut worker, 2), ["/w/3", "/w/2"].map(PathBuf::from));
    assert!(recent(&mut worker, 0).is_empty());
}

#[test]
fn recent_folders_are_empty_when_the_store_cannot_be_read() {
    let (_dir, mut worker, conn) = fixture();
    created_id(worker.handle(create_in("/work/a")));
    conn.execute_batch("ALTER TABLE conversations RENAME COLUMN folder TO gone")
        .unwrap();
    assert!(recent(&mut worker, 12).is_empty());
}

#[test]
fn resume_returns_the_stored_folder_or_none() {
    let (_dir, mut worker, _conn) = fixture();
    let with = created_id(worker.handle(create_in("/work/a")));
    let without = created_id(worker.handle(create(user("q"), vec![])));
    let Some(StoreReply::Resumed { folder, .. }) = worker.handle(resume(with)) else {
        panic!("expected Resumed");
    };
    assert_eq!(folder, Some(PathBuf::from("/work/a")));
    let Some(StoreReply::Resumed { folder, .. }) = worker.handle(resume(without)) else {
        panic!("expected Resumed");
    };
    assert_eq!(folder, None);
}

#[test]
fn a_create_with_an_unknown_profile_fails_before_the_insert() {
    let (_dir, mut worker, conn) = fixture();
    let StoreCmd::Create {
        pane,
        tag,
        extras,
        first,
        origin,
        folder,
        open,
        ..
    } = create(user("q"), vec![])
    else {
        unreachable!()
    };
    let reply = worker.handle(StoreCmd::Create {
        pane,
        profile: "reviewer".into(),
        tag,
        extras,
        first,
        origin,
        folder,
        open,
    });
    assert!(
        matches!(reply, Some(StoreReply::Failed { .. })),
        "{reply:?}"
    );
    assert_eq!(count(&conn, "conversations"), 0);
}

#[test]
fn a_resume_skips_and_counts_a_row_of_an_unknown_role() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    conn.execute(
        "INSERT INTO messages(conversation_id, seq, role, content, engine, model, status, created_at)
         VALUES (?1, 50, 'tool', 'from the future', 'e', NULL, 'complete', 1)",
        [id],
    )
    .unwrap();
    let Some(StoreReply::Resumed {
        messages, skipped, ..
    }) = worker.handle(resume(id))
    else {
        panic!("expected Resumed");
    };
    assert_eq!(skipped, 1);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, Role::User);
}

#[test]
fn recent_folders_answer_after_a_v2_store_migrates_to_v3() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    Connection::open(&db)
        .unwrap()
        .execute_batch(include_str!("../../../../tests/fixtures/chat_store/v2.sql"))
        .unwrap();
    let mut worker = worker_at(&db);
    let folders = recent(&mut worker, 12);
    assert!(
        folders.contains(&PathBuf::from("/home/u/work/parser")),
        "{folders:?}"
    );
}

// ---- usage (ai-cost 1b.2) --------------------------------------------------

use crate::core::ai::chat::usage::TurnUsage;

const DAY: i64 = 86_400;

fn record(conversation: Option<i64>, usage: TurnUsage) -> StoreCmd {
    StoreCmd::RecordUsage {
        pane: pane(),
        conversation,
        engine: "ollama".into(),
        role: "chat".into(),
        worker: None,
        usage: Box::new(usage),
    }
}

fn tokens(input: u64, output: u64) -> TurnUsage {
    TurnUsage {
        input: Some(input),
        output: Some(output),
        model: Some("llama3".into()),
        ..TurnUsage::default()
    }
}

/// The `today` and `problem` of a usage reply.
fn usage_reply(reply: Option<StoreReply>) -> (Option<u64>, Option<String>) {
    match reply {
        Some(StoreReply::UsageRecorded { today, problem, .. }) => (today, problem),
        other => panic!("expected UsageRecorded, got {other:?}"),
    }
}

/// The per-engine dollars of a usage reply.
fn cost_reply(reply: Option<StoreReply>) -> Vec<(String, u64)> {
    match reply {
        Some(StoreReply::UsageRecorded { cost, .. }) => cost,
        other => panic!("expected UsageRecorded, got {other:?}"),
    }
}

fn record_for(engine: &str, usage: TurnUsage) -> StoreCmd {
    StoreCmd::RecordUsage {
        pane: pane(),
        conversation: None,
        engine: engine.into(),
        role: "chat".into(),
        worker: None,
        usage: Box::new(usage),
    }
}

fn usage_count(conn: &Connection) -> i64 {
    count(conn, "turn_usage")
}

fn old_row(conn: &Connection, age_secs: i64) {
    conn.execute(
        "INSERT INTO turn_usage(ts, engine, output) VALUES (?1, 'ollama', 1)",
        [now() - age_secs],
    )
    .unwrap();
}

#[test]
fn a_usage_row_is_stored_and_the_reply_carries_the_day_total() {
    let (_dir, mut worker, conn) = fixture();
    let first = usage_reply(worker.handle(record(None, tokens(100, 20))));
    let second = usage_reply(worker.handle(record(None, tokens(0, 5))));
    assert_eq!(first, (Some(120), None));
    assert_eq!(second, (Some(125), None));
    assert_eq!(usage_count(&conn), 2);
}

#[test]
fn a_count_the_engine_did_not_report_stays_null() {
    let (_dir, mut worker, conn) = fixture();
    let only_output = TurnUsage {
        output: Some(5),
        ..TurnUsage::default()
    };
    worker.handle(record(None, only_output));
    type Row = (
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
    );
    let row: Row = conn
        .query_row(
            "SELECT input, output, cache_read, cost_micros, model FROM turn_usage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(row, (None, Some(5), None, None, None));
}

/// The `engine`, `role` and `model` of every stored usage row, oldest first.
fn stored_models(conn: &Connection) -> Vec<(String, String, Option<String>)> {
    conn.prepare("SELECT engine, role, model FROM turn_usage ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn mixed_usage() -> TurnUsage {
    TurnUsage {
        input: Some(3),
        output: Some(4),
        multi_model: true,
        ..TurnUsage::default()
    }
}

#[test]
fn a_multi_model_turn_is_stored_with_the_mixed_marker() {
    let (_dir, mut worker, conn) = fixture();
    worker.handle(record_for("gemini", mixed_usage()));
    worker.handle(record_for("claude", mixed_usage()));
    assert_eq!(
        stored_models(&conn),
        vec![
            ("gemini".into(), "chat".into(), Some("mixed".into())),
            ("claude".into(), "chat".into(), Some("mixed".into())),
        ]
    );
}

#[test]
fn side_and_worker_rows_of_a_multi_model_run_are_marked_too() {
    let (_dir, mut worker, conn) = fixture();
    for (role, who) in [("compaction", None), ("worker", Some("r1.w1"))] {
        worker.handle(StoreCmd::RecordUsage {
            pane: pane(),
            conversation: None,
            engine: "gemini".into(),
            role: role.into(),
            worker: who.map(str::to_owned),
            usage: Box::new(mixed_usage()),
        });
    }
    let models: Vec<_> = stored_models(&conn).into_iter().map(|r| r.2).collect();
    assert_eq!(models, vec![Some("mixed".into()); 2]);
}

#[test]
fn a_single_model_turn_keeps_its_model_and_an_unknown_one_stays_null() {
    let (_dir, mut worker, conn) = fixture();
    worker.handle(record_for("ollama", tokens(1, 2)));
    worker.handle(record_for(
        "ollama",
        TurnUsage {
            output: Some(1),
            ..TurnUsage::default()
        },
    ));
    let models: Vec<_> = stored_models(&conn).into_iter().map(|r| r.2).collect();
    assert_eq!(models, vec![Some("llama3".into()), None]);
}

#[test]
fn a_row_keeps_its_role_and_flags() {
    let (_dir, mut worker, conn) = fixture();
    let mut usage = tokens(1, 2);
    usage.partial = true;
    usage.cost_micros = Some(4_900);
    usage.cost_source = Some(crate::core::ai::chat::usage::CostSource::EngineList);
    let cmd = StoreCmd::RecordUsage {
        pane: pane(),
        conversation: None,
        engine: "claude".into(),
        role: "compaction".into(),
        worker: None,
        usage: Box::new(usage),
    };
    worker.handle(cmd);
    let row: (String, String, i64, i64, String) = conn
        .query_row(
            "SELECT engine, role, partial, cost_micros, cost_source FROM turn_usage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "claude".into(),
            "compaction".into(),
            1,
            4_900,
            "engine_list".into()
        )
    );
}

#[test]
fn a_row_links_to_the_conversation_of_its_pane_or_to_none() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    worker.handle(record(None, tokens(1, 1)));
    worker.handle(record(Some(id), tokens(1, 1)));
    // A conversation another pane deleted: the row is kept, unlinked.
    worker.handle(record(Some(9_999), tokens(1, 1)));
    let links: Vec<Option<i64>> = conn
        .prepare("SELECT conversation_id FROM turn_usage ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(links, vec![Some(id), Some(id), None]);
}

#[test]
fn deleting_a_conversation_through_the_store_keeps_its_usage() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("ZZ-MARKER-ZZ"), vec![])));
    for _ in 0..3 {
        worker.handle(record(Some(id), tokens(2, 3)));
    }
    assert!(matches!(
        worker.handle(delete(id)),
        Some(StoreReply::Deleted { .. })
    ));
    let kept: (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COUNT(conversation_id), SUM(output) FROM turn_usage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(kept, (3, 0, 9));
}

#[test]
fn no_usage_row_holds_message_text() {
    let (dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("ZZ-MARKER-ZZ"), vec![])));
    worker.handle(record(Some(id), tokens(2, 3)));
    let text: String = conn
        .query_row(
            "SELECT quote(engine) || quote(model) || quote(role) || quote(worker)
             FROM turn_usage",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!text.contains("ZZ-MARKER-ZZ"), "{text}");
    drop(dir);
}

#[test]
fn a_write_prunes_rows_older_than_ninety_days() {
    let (_dir, mut worker, conn) = fixture();
    old_row(&conn, 91 * DAY);
    old_row(&conn, 89 * DAY);
    worker.handle(record(None, tokens(1, 1)));
    // The 91-day row went; the 89-day row and the new one stay.
    assert_eq!(usage_count(&conn), 2);
}

#[test]
fn pruning_keeps_the_ninetieth_day() {
    let (_dir, _worker, conn) = fixture();
    let mut conn = conn;
    let at = now();
    for ts in [at - 91 * DAY, at - 90 * DAY, at - 89 * DAY] {
        conn.execute(
            "INSERT INTO turn_usage(ts, engine, output) VALUES (?1, 'ollama', 1)",
            [ts],
        )
        .unwrap();
    }
    assert_eq!(prune_usage(&mut conn, at).unwrap(), 1);
    assert_eq!(usage_count(&conn), 2);
    // A clock before every row removes nothing.
    assert_eq!(prune_usage(&mut conn, at - 1_000 * DAY).unwrap(), 0);
}

#[test]
fn opening_the_store_prunes_old_rows_and_leaves_conversations() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    {
        let conn = open_as(&db, me()).unwrap();
        seed(&conn, 1);
        conn.execute("UPDATE conversations SET updated_at = 1", [])
            .unwrap();
        old_row(&conn, 200 * DAY);
        old_row(&conn, 10 * DAY);
    }
    let mut worker = worker_at(&db);
    recent(&mut worker, 5);
    let conn = Connection::open(&db).unwrap();
    assert_eq!(usage_count(&conn), 1);
    assert_eq!(count(&conn, "conversations"), 1);
}

/// A store whose usage inserts (or deletes) fail with a raw error that holds a
/// marker and a path.
fn failing_worker(dir: &TempDir, trigger: &str) -> Worker {
    let db = db_path(dir);
    let trigger = trigger.to_owned();
    Worker::new(move || {
        let conn = open_as(&db, me())?;
        conn.execute_batch(&trigger).unwrap();
        Ok(conn)
    })
}

const FAIL_INSERT: &str = "CREATE TRIGGER boom BEFORE INSERT ON turn_usage BEGIN
    SELECT RAISE(ABORT, 'ZZ-MARKER-ZZ /home/secret/chat.db'); END;";
const FAIL_PRUNE: &str = "CREATE TRIGGER boom BEFORE DELETE ON turn_usage BEGIN
    SELECT RAISE(ABORT, 'ZZ-MARKER-ZZ /home/secret/chat.db'); END;";

#[test]
fn a_failed_usage_insert_is_reported_without_text_and_conversations_still_save() {
    let dir = TempDir::new().unwrap();
    let mut worker = failing_worker(&dir, FAIL_INSERT);
    let id = created_id(worker.handle(create(user("hi"), vec![])));
    let (today, problem) = usage_reply(worker.handle(record(Some(id), tokens(1, 1))));
    let reason = problem.expect("a failed insert is reported");
    assert_eq!(today, None);
    assert!(
        !reason.contains("ZZ-MARKER-ZZ") && !reason.contains("/home"),
        "{reason}"
    );
    assert!(!reason.is_empty() && reason.chars().count() <= ERROR_MAX);
    assert!(
        worker
            .handle(append(id, reply_msg("ok", MsgStatus::Complete)))
            .is_none()
    );
    let conn = Connection::open(db_path(&dir)).unwrap();
    assert_eq!(rows(&conn, id).len(), 2);
}

#[test]
fn a_failed_prune_is_reported_and_the_new_row_is_kept() {
    let dir = TempDir::new().unwrap();
    {
        let conn = open_as(&db_path(&dir), me()).unwrap();
        old_row(&conn, 200 * DAY);
    }
    let mut worker = failing_worker(&dir, FAIL_PRUNE);
    let (today, problem) = usage_reply(worker.handle(record(None, tokens(1, 1))));
    let reason = problem.expect("a failed prune is reported");
    assert!(
        !reason.contains("ZZ-MARKER-ZZ") && !reason.contains("/home"),
        "{reason}"
    );
    assert_eq!(today, Some(2));
    let conn = Connection::open(db_path(&dir)).unwrap();
    assert_eq!(usage_count(&conn), 2);
}

#[test]
fn a_usage_table_that_cannot_be_made_is_reported() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    {
        let conn = open_as(&db, me()).unwrap();
        conn.execute_batch("DROP TABLE turn_usage; CREATE VIEW turn_usage AS SELECT 1 AS ts;")
            .unwrap();
    }
    let mut worker = worker_at(&db);
    let (today, problem) = usage_reply(worker.handle(record(None, tokens(1, 1))));
    assert_eq!(today, None);
    assert!(problem.is_some());
}

// ---- usage review fixes ----------------------------------------------------

#[test]
fn a_clock_behind_the_newest_row_prunes_nothing_even_for_old_rows() {
    let (_dir, _worker, mut conn) = fixture();
    let at = now();
    old_row(&conn, 200 * DAY);
    conn.execute(
        "INSERT INTO turn_usage(ts, engine, output) VALUES (?1, 'ollama', 1)",
        [at + DAY],
    )
    .unwrap();
    assert_eq!(prune_usage(&mut conn, at).unwrap(), 0);
    assert_eq!(usage_count(&conn), 2);
}

#[test]
fn a_resumed_pane_stops_pointing_at_its_created_conversation() {
    let (_dir, mut worker, conn) = fixture();
    let created = created_id(worker.handle(create(user("one"), vec![])));
    let other = created_id(worker.handle(StoreCmd::Create {
        pane: PaneId::for_test(3),
        profile: "programmer".into(),
        tag: None,
        extras: vec![],
        first: user("two"),
        origin: None,
        folder: None,
        open: vec![],
    }));
    assert!(matches!(
        worker.handle(resume(other)),
        Some(StoreReply::Resumed { .. })
    ));
    // The pane left `created`; a detached pane now stores unlinked.
    worker.handle(record(None, tokens(1, 1)));
    let link: Option<i64> = conn
        .query_row("SELECT conversation_id FROM turn_usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(link, None, "not linked to {created}");
}

#[test]
fn a_panic_while_recording_usage_shows_a_fixed_reason() {
    let (_dir, mut worker, _conn) = fixture();
    let reply = worker.guarded_with(record(None, tokens(1, 1)), |_, _| {
        panic!("ZZ-MARKER-ZZ /home/secret")
    });
    let (today, problem) = usage_reply(reply);
    assert_eq!((today, problem.as_deref()), (None, Some("internal error")));
}

#[test]
fn huge_counts_are_clamped_so_the_day_total_cannot_overflow() {
    let (_dir, mut worker, conn) = fixture();
    let big = TurnUsage {
        input: Some(u64::MAX),
        output: Some(u64::MAX),
        ..TurnUsage::default()
    };
    for _ in 0..3 {
        let (today, problem) = usage_reply(worker.handle(record(None, big.clone())));
        assert!(
            today.is_some() && problem.is_none(),
            "{today:?} {problem:?}"
        );
    }
    let max: i64 = conn
        .query_row("SELECT MAX(input) FROM turn_usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(max, 1_000_000_000_000_000);
}

// ---- /cost report (ai-cost 1c.3) -------------------------------------------

use crate::core::ai::chat::usage_view::UsageRow;

fn report(conversation: Option<i64>) -> StoreCmd {
    StoreCmd::UsageReport {
        pane: pane(),
        conversation,
    }
}

fn rows_of(reply: Option<StoreReply>) -> Vec<UsageRow> {
    match reply {
        Some(StoreReply::UsageReport {
            data: Some(data), ..
        }) => data.rows,
        other => panic!("expected a report, got {other:?}"),
    }
}

/// Seconds since the epoch of local 2026-06-15 12:00 moved by `modifiers`
/// (SQLite date modifiers, read as local time): a fixed "now" and fixed rows,
/// whatever the machine's zone and clock.
fn local(conn: &Connection, modifiers: &str) -> i64 {
    conn.query_row(
        &format!("SELECT CAST(strftime('%s', '2026-06-15 12:00:00', {modifiers}'utc') AS INTEGER)"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}

struct Put<'a> {
    ts: i64,
    conv: Option<i64>,
    engine: &'a str,
    role: &'a str,
    input: Option<i64>,
    out: i64,
    cost: Option<i64>,
}

fn put(conn: &Connection, p: Put) {
    conn.execute(
        "INSERT INTO turn_usage(ts, conversation_id, engine, model, role, input, output,
             cost_micros)
         VALUES (?1, ?2, ?3, 'm', ?4, ?5, ?6, ?7)",
        rusqlite::params![p.ts, p.conv, p.engine, p.role, p.input, p.out, p.cost],
    )
    .unwrap();
}

fn at_ts(ts: i64, engine: &str, input: Option<i64>, out: i64) -> Put<'_> {
    Put {
        ts,
        conv: None,
        engine,
        role: "chat",
        input,
        out,
        cost: None,
    }
}

#[test]
fn local_days_are_counted_back_from_the_local_day_of_now() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    // (modifiers, expected days_ago): the edges of the 7-day window and the
    // local midnight either side.
    let table = [
        ("'start of day', '+1 minutes', ", 0),
        ("'start of day', '-1 minutes', ", 1),
        ("'-6 days', ", 6),
        ("'-7 days', ", 7),
        ("'-8 days', ", 8),
    ];
    for (modifiers, _) in table {
        let ts = local(&conn, modifiers);
        put(&conn, at_ts(ts, &format!("e{ts}"), Some(1), 1));
    }
    let rows = usage_report(&conn, None, now).unwrap();
    assert_eq!(rows.len(), table.len());
    for (modifiers, days) in table {
        let ts = local(&conn, modifiers);
        let row = rows.iter().find(|r| r.engine == format!("e{ts}")).unwrap();
        assert_eq!(row.days_ago, days, "{modifiers}");
    }
}

#[test]
fn the_report_sums_per_day_engine_and_model_and_counts_chat_turns_only() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    put(
        &conn,
        Put {
            cost: Some(100),
            ..at_ts(now, "claude", Some(10), 5)
        },
    );
    put(
        &conn,
        Put {
            cost: Some(100),
            ..at_ts(now - 60, "claude", Some(1), 1)
        },
    );
    put(
        &conn,
        Put {
            role: "compaction",
            ..at_ts(now - 120, "claude", Some(4), 4)
        },
    );
    let rows = usage_report(&conn, None, now).unwrap();
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!((r.turns, r.records, r.costed), (2, 3, 2));
    assert_eq!((r.input, r.output, r.total), (Some(15), Some(10), Some(25)));
    assert_eq!((r.cost_micros, r.partial), (Some(200), false));
}

#[test]
fn a_missing_count_stays_none_and_marks_the_row_partial() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    put(&conn, at_ts(now, "ollama", None, 9));
    let rows = usage_report(&conn, None, now).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].input,
            rows[0].output,
            rows[0].total,
            rows[0].partial
        ),
        (None, Some(9), None, true)
    );
}

#[test]
fn rows_of_the_asking_conversation_are_flagged_and_survive_other_chats() {
    let (_dir, mut worker, conn) = fixture();
    let mine = created_id(worker.handle(create(user("a"), vec![])));
    let other = created_id(worker.handle(create(user("b"), vec![])));
    let now = local(&conn, "");
    for conv in [Some(mine), Some(other), None] {
        put(
            &conn,
            Put {
                conv,
                ..at_ts(now, "claude", Some(1), 1)
            },
        );
    }
    let rows = usage_report(&conn, Some(mine), now).unwrap();
    let chat: u64 = rows.iter().filter(|r| r.in_chat).map(|r| r.turns).sum();
    let all: u64 = rows.iter().map(|r| r.turns).sum();
    assert_eq!((chat, all), (1, 3));
    // A pane that does not know its id yet is read as the conversation the
    // store created for it (the last one here).
    let pending = rows_of(worker.handle(report(None)));
    let pending_chat: u64 = pending.iter().filter(|r| r.in_chat).map(|r| r.turns).sum();
    assert_eq!(pending_chat, 1);
}

#[test]
fn a_report_of_an_empty_store_is_an_empty_list_not_a_failure() {
    let (_dir, mut worker, _conn) = fixture();
    assert_eq!(rows_of(worker.handle(report(None))), Vec::new());
}

#[test]
fn a_report_never_creates_the_table_and_a_missing_one_is_empty() {
    let (_dir, _worker, conn) = fixture();
    conn.execute_batch("DROP TABLE turn_usage").unwrap();
    assert_eq!(
        usage_report(&conn, None, local(&conn, "")).unwrap(),
        Vec::new()
    );
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'turn_usage'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0, "reading must not run DDL");
}

#[test]
fn a_report_that_cannot_be_read_says_unavailable() {
    let (_dir, mut worker, conn) = fixture();
    conn.execute_batch("DROP TABLE turn_usage; CREATE VIEW turn_usage AS SELECT 1 AS ts;")
        .unwrap();
    assert_eq!(
        worker.handle(report(None)),
        Some(StoreReply::UsageReport {
            pane: pane(),
            data: None
        })
    );
}

// ---- orchestrator runs (S9) ------------------------------------------------

fn stored_run(id: u64, phase: RunPhase) -> Box<RunRecord> {
    Box::new(RunRecord {
        id,
        goal: "g".into(),
        phase,
        workers: vec![WorkerRecord {
            id: 1,
            kind: "review".into(),
            engine: "codex".into(),
            model: None,
            status: "running".into(),
        }],
        folder: None,
        supersedes: None,
        trail: None,
    })
}

#[test]
fn a_saved_run_is_written_silently_and_a_restart_finds_it_interrupted() {
    let (_dir, mut worker, conn) = fixture();
    let saved = worker.handle(StoreCmd::SaveRun {
        pane: pane(),
        run: stored_run(5, RunPhase::Live),
    });
    assert_eq!(saved, None);
    assert_eq!(count(&conn, "runs"), 1);
    // This process owns it, so it is not interrupted.
    let own = worker.handle(StoreCmd::RecoverRuns { pane: pane() });
    assert_eq!(
        own,
        Some(StoreReply::RunsRecovered {
            pane: pane(),
            runs: vec![]
        })
    );
    // A process that is gone owned it.
    conn.execute("UPDATE runs SET owner = 4000000, token = token + 1", [])
        .unwrap();
    let Some(StoreReply::RunsRecovered { runs, .. }) =
        worker.handle(StoreCmd::RecoverRuns { pane: pane() })
    else {
        panic!("expected the recovered runs");
    };
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].id, runs[0].phase), (5, RunPhase::Interrupted));
    assert_eq!(runs[0].workers[0].status, "running");
}

#[test]
fn run_commands_on_an_unusable_store_answer_failures() {
    let mut worker = Worker::new(|| Err(StoreError::NoPath));
    assert_eq!(
        worker.handle(StoreCmd::SaveRun {
            pane: pane(),
            run: stored_run(1, RunPhase::Live)
        }),
        Some(StoreReply::RunsFailed {
            pane: pane(),
            saving: true
        })
    );
    assert_eq!(
        worker.handle(StoreCmd::RecoverRuns { pane: pane() }),
        Some(StoreReply::RunsFailed {
            pane: pane(),
            saving: false
        })
    );
}

// ---- the status segment's figures (ai-cost 2a.3) ----------------------------

#[test]
fn the_day_total_is_input_plus_output_and_skips_unknown_totals_and_the_cache() {
    let (_dir, mut worker, _conn) = fixture();
    // Output only: the total is unknown, so the day has no known total yet.
    let only_output = TurnUsage {
        output: Some(9),
        ..TurnUsage::default()
    };
    assert_eq!(
        usage_reply(worker.handle(record(None, only_output))).0,
        None
    );
    // Cache counts are not part of the total.
    let cached = TurnUsage {
        cache_read: Some(1000),
        cache_write: Some(1000),
        ..tokens(1, 1)
    };
    assert_eq!(usage_reply(worker.handle(record(None, cached))).0, Some(2));
}

#[test]
fn the_reply_sums_todays_dollars_per_engine_and_leaves_other_days_out() {
    let (_dir, mut worker, conn) = fixture();
    conn.execute(
        "INSERT INTO turn_usage(ts, engine, output, cost_micros) VALUES (?1, 'claude', 1, 777)",
        [now() - 2 * DAY],
    )
    .unwrap();
    let dollars = |micros| TurnUsage {
        cost_micros: Some(micros),
        ..tokens(1, 1)
    };
    cost_reply(worker.handle(record_for("claude", dollars(400))));
    cost_reply(worker.handle(record_for("ollama", tokens(1, 1))));
    cost_reply(worker.handle(record_for("codex", dollars(50))));
    let last = cost_reply(worker.handle(record_for("claude", dollars(100))));
    assert_eq!(last, [("claude".to_owned(), 500), ("codex".to_owned(), 50)]);
}

// ---- today's figures at open and across midnight (ai-cost 2a review) ---------

fn today_reply(worker: &mut Worker) -> StoreReply {
    worker
        .handle(StoreCmd::UsageToday { pane: pane() })
        .expect("a reply")
}

#[test]
fn reading_today_gives_the_figures_and_the_next_midnight_without_writing() {
    let (_dir, mut worker, conn) = fixture();
    let StoreReply::UsageRecorded {
        today,
        cost,
        until,
        read_problem,
        problem,
        ..
    } = today_reply(&mut worker)
    else {
        panic!("expected UsageRecorded");
    };
    assert_eq!(
        (today, cost, read_problem, problem),
        (None, Vec::new(), None, None)
    );
    let until = until.expect("the day was read");
    let at = now();
    // Midnight is at most a day (plus a DST hour) away and still ahead.
    assert!(until > at && until <= at + DAY + 3_600, "{until} vs {at}");
    assert_eq!(usage_count(&conn), 0, "reading writes nothing");
}

#[test]
fn reading_today_sees_what_was_recorded() {
    let (_dir, mut worker, _conn) = fixture();
    worker.handle(record(None, tokens(100, 20)));
    let StoreReply::UsageRecorded { today, until, .. } = today_reply(&mut worker) else {
        panic!("expected UsageRecorded");
    };
    assert_eq!((today, until.is_some()), (Some(120), true));
}

// Spec (never fail silently): a read that fails is not "no data".
#[test]
fn a_day_that_cannot_be_read_says_so_and_carries_no_figures() {
    let dir = TempDir::new().unwrap();
    {
        let conn = open_as(&db_path(&dir), me()).unwrap();
        // A table of the wrong shape: the read fails, the table exists.
        conn.execute_batch(
            "DROP TABLE turn_usage; CREATE TABLE turn_usage (ts INTEGER, engine TEXT)",
        )
        .unwrap();
    }
    let mut worker = worker_at(&db_path(&dir));
    let StoreReply::UsageRecorded {
        today,
        cost,
        until,
        read_problem,
        problem,
        ..
    } = today_reply(&mut worker)
    else {
        panic!("expected UsageRecorded");
    };
    assert_eq!(
        (today, cost, until, problem),
        (None, Vec::new(), None, None)
    );
    let reason = read_problem.expect("the failure is reported");
    assert!(!reason.is_empty() && !reason.contains('/'), "{reason}");
}

// Opening the store may prune old usage (as for every command); the read
// itself adds nothing and runs no DDL.
#[test]
fn reading_the_day_of_a_store_without_the_table_is_no_data_not_a_problem() {
    let (_dir, mut worker, conn) = fixture();
    conn.execute_batch("DROP TABLE turn_usage").unwrap();
    let StoreReply::UsageRecorded {
        today,
        cost,
        until,
        read_problem,
        problem,
        ..
    } = today_reply(&mut worker)
    else {
        panic!("expected UsageRecorded");
    };
    assert_eq!(
        (today, cost, read_problem, problem),
        (None, Vec::new(), None, None)
    );
    assert!(until.expect("the day was read") > now());
    let back: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'turn_usage'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(back, 0, "reading never creates the table");
}

// A panic while reading is a read problem: it never spends the write notice.
#[test]
fn a_panic_while_reading_the_day_is_a_read_problem_with_a_fixed_reason() {
    let (_dir, mut worker, _conn) = fixture();
    let reply = worker.guarded_with(StoreCmd::UsageToday { pane: pane() }, |_, _| {
        panic!("ZZ-MARKER-ZZ /home/secret")
    });
    let Some(StoreReply::UsageRecorded {
        until,
        read_problem,
        problem,
        ..
    }) = reply
    else {
        panic!("expected UsageRecorded, got {reply:?}");
    };
    assert_eq!(
        (until, read_problem.as_deref(), problem),
        (None, Some("internal error"), None)
    );
}

#[test]
fn a_handle_without_a_thread_answers_the_run_commands() {
    let (tx, mut rx) = mpsc::channel(8);
    let handle = spawn_with(
        |_| Err(std::io::Error::other("no threads left")),
        || Err(StoreError::NoPath),
        tx,
    );
    handle.send(StoreCmd::SaveRun {
        pane: pane(),
        run: stored_run(1, RunPhase::Live),
    });
    handle.send(StoreCmd::RecoverRuns { pane: pane() });
    assert_eq!(
        rx.blocking_recv(),
        Some(StoreReply::RunsFailed {
            pane: pane(),
            saving: true
        })
    );
    assert_eq!(
        rx.blocking_recv(),
        Some(StoreReply::RunsFailed {
            pane: pane(),
            saving: false
        })
    );
}

// The close of a run is never dropped for a busy queue: commands go over an
// unbounded queue (only replies use a bounded channel), and `shutdown` drains
// it before it returns.
#[test]
fn the_close_of_a_run_survives_a_long_queue() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let (tx, _rx) = mpsc::channel(1);
    let handle = spawn_at(Some(db.clone()), tx);
    for n in 0..300u64 {
        handle.send(StoreCmd::SaveRun {
            pane: pane(),
            run: stored_run(n % 7 + 1, RunPhase::Live),
        });
    }
    handle.send(StoreCmd::SaveRun {
        pane: pane(),
        run: stored_run(3, RunPhase::Ended),
    });
    handle.shutdown(Duration::from_secs(10));
    let conn = Connection::open(&db).unwrap();
    let phase: String = conn
        .query_row("SELECT phase FROM runs WHERE id = 3", [], |r| r.get(0))
        .unwrap();
    assert_eq!(phase, "ended");
}

// ---- worker usage (ai-cost 5.1) --------------------------------------------

fn worker_record(usage: TurnUsage) -> StoreCmd {
    StoreCmd::RecordUsage {
        pane: pane(),
        conversation: None,
        engine: "codex".into(),
        role: "worker".into(),
        worker: Some("3.2".into()),
        usage: Box::new(usage),
    }
}

#[test]
fn a_worker_row_keeps_its_role_and_worker_id_and_counts_in_the_day() {
    let (_dir, mut worker, conn) = fixture();
    worker.handle(record(None, tokens(100, 20)));
    let reply = worker.handle(worker_record(tokens(30, 5)));
    let row: (String, Option<String>) = conn
        .query_row(
            "SELECT role, worker FROM turn_usage WHERE role = 'worker'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, ("worker".into(), Some("3.2".into())));
    let chat_worker: Option<String> = conn
        .query_row(
            "SELECT worker FROM turn_usage WHERE role = 'chat'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(chat_worker, None);
    // The status segment and the day thresholds read this sum.
    assert_eq!(usage_reply(reply), (Some(155), None));
}

// S1/W2: the dollars of a worker row are in the day's cost of its engine.
#[test]
fn a_worker_row_with_dollars_adds_to_the_days_cost_of_its_engine() {
    let (_dir, mut worker, _conn) = fixture();
    let dollars = |micros| TurnUsage {
        cost_micros: Some(micros),
        ..tokens(30, 5)
    };
    cost_reply(worker.handle(record_for("codex", dollars(400))));
    let last = cost_reply(worker.handle(worker_record(dollars(600))));
    assert_eq!(last, [("codex".to_owned(), 1_000)]);
}

#[test]
fn the_report_folds_worker_rows_into_the_totals_and_apart() {
    let (_dir, mut worker, conn) = fixture();
    let now = local(&conn, "");
    put(&conn, at_ts(now, "claude", Some(100), 20));
    put(
        &conn,
        Put {
            role: "worker",
            ..at_ts(now, "claude", Some(30), 5)
        },
    );
    // A worker row that lacks its input: its total is unknown, and it is
    // marked, not counted as 0.
    put(
        &conn,
        Put {
            role: "worker",
            ..at_ts(now, "claude", None, 9)
        },
    );
    let rows = rows_of(worker.handle(report(None)));
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.records, row.turns, row.workers), (3, 1, 2));
    assert_eq!(row.total, Some(155));
    assert_eq!(row.worker_total, Some(35));
    assert!(row.worker_partial);
}

#[test]
fn a_report_without_worker_rows_has_no_worker_figures() {
    let (_dir, mut worker, conn) = fixture();
    put(&conn, at_ts(local(&conn, ""), "claude", Some(1), 1));
    let rows = rows_of(worker.handle(report(None)));
    assert_eq!(
        (
            rows[0].workers,
            rows[0].worker_total,
            rows[0].worker_partial
        ),
        (0, None, false)
    );
}

#[test]
fn a_partial_flag_marks_the_worker_figure() {
    let (_dir, mut worker, conn) = fixture();
    let mut usage = tokens(4, 4);
    usage.partial = true;
    worker.handle(worker_record(usage));
    let rows = rows_of(worker.handle(report(None)));
    assert_eq!(
        (
            rows[0].workers,
            rows[0].worker_total,
            rows[0].worker_partial
        ),
        (1, Some(8), true)
    );
    let _ = conn;
}

#[test]
fn the_cache_share_counts_only_records_that_reported_input_and_cache() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    let ins = |engine: &str, input: Option<i64>, read: Option<i64>, write: Option<i64>| {
        conn.execute(
            "INSERT INTO turn_usage(ts, engine, model, role, input, output, cache_read, cache_write)
             VALUES (?1, ?2, 'm', 'chat', ?3, 1, ?4, ?5)",
            rusqlite::params![now, engine, input, read, write],
        )
        .unwrap();
    };
    // Claude: disjoint buckets, the write counts in the base.
    ins("claude", Some(10), Some(80), Some(10));
    // A record with no cache report stays out of both sides.
    ins("claude", Some(500), None, None);
    // Net input and no write bucket (codex): base = input + read.
    ins("codex", Some(20), Some(80), None);
    // Ollama never reports a cache.
    ins("ollama", Some(7), None, None);
    let rows = usage_report(&conn, None, now).unwrap();
    let of = |e: &str| rows.iter().find(|r| r.engine == e).unwrap();
    assert_eq!(
        (of("claude").cache_hit, of("claude").cache_base),
        (Some(80), Some(100))
    );
    assert_eq!(
        (of("codex").cache_hit, of("codex").cache_base),
        (Some(80), Some(100))
    );
    assert_eq!(
        (of("ollama").cache_hit, of("ollama").cache_base),
        (None, None)
    );
}

#[test]
fn the_cache_gap_counts_records_without_a_usable_cache_figure() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    let ins = |engine: &str, input: Option<i64>, read: Option<i64>, write: Option<i64>| {
        conn.execute(
            "INSERT INTO turn_usage(ts, engine, model, role, input, output, cache_read, cache_write)
             VALUES (?1, ?2, 'm', 'chat', ?3, 1, ?4, ?5)",
            rusqlite::params![now, engine, input, read, write],
        )
        .unwrap();
    };
    // 1 with cache, 2 without: gap 2.
    ins("codex", Some(20), Some(80), None);
    ins("codex", Some(5), None, None);
    ins("codex", None, Some(3), None);
    // Claude with a read but no write bucket: not counted as a 0 write.
    ins("claude", Some(10), Some(80), Some(10));
    ins("claude", Some(10), Some(80), None);
    let rows = usage_report(&conn, None, now).unwrap();
    let of = |e: &str| rows.iter().find(|r| r.engine == e).unwrap();
    assert_eq!(
        (
            of("codex").cache_hit,
            of("codex").cache_base,
            of("codex").cache_gap
        ),
        (Some(80), Some(100), 2)
    );
    assert_eq!(
        (
            of("claude").cache_hit,
            of("claude").cache_base,
            of("claude").cache_gap
        ),
        (Some(80), Some(100), 1)
    );
}

#[test]
fn a_record_stores_prefill_and_load_and_leaves_missing_ones_null() {
    let (_dir, _worker, mut conn) = fixture();
    let usage = |prefill_ms, load_ms| TurnUsage {
        input: Some(10),
        prefill_ms,
        load_ms,
        ..TurnUsage::default()
    };
    let _ = record_usage(
        &mut conn,
        None,
        ("ollama", "chat", None),
        &usage(Some(5), Some(115)),
    )
    .unwrap();
    let _ = record_usage(
        &mut conn,
        None,
        ("ollama", "chat", None),
        &usage(None, None),
    )
    .unwrap();
    let stored: Vec<(Option<i64>, Option<i64>)> = conn
        .prepare("SELECT prefill_ms, load_ms FROM turn_usage ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored, [(Some(5), Some(115)), (None, None)]);
}

#[test]
fn the_report_sums_prefill_over_the_full_prompt_and_counts_the_gap() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    let ins = |engine: &str, input: Option<i64>, read: Option<i64>, prefill: Option<i64>| {
        conn.execute(
            "INSERT INTO turn_usage(ts, engine, model, role, input, output, cache_read, prefill_ms)
             VALUES (?1, ?2, 'm', 'chat', ?3, 1, ?4, ?5)",
            rusqlite::params![now, engine, input, read, prefill],
        )
        .unwrap();
    };
    // Ollama: the input is the full prompt. One record has no prefill.
    ins("ollama", Some(3000), None, Some(5));
    ins("ollama", Some(600), None, Some(1));
    ins("ollama", Some(50), None, None);
    // llama.cpp: the prompt is the fresh tokens plus the cached ones.
    ins("llamacpp", Some(1), Some(4598), Some(10));
    // A cloud engine reports none.
    ins("claude", Some(10), Some(80), None);
    let rows = usage_report(&conn, None, now).unwrap();
    let of = |e: &str| rows.iter().find(|r| r.engine == e).unwrap();
    let got = |e: &str| (of(e).prefill_ms, of(e).prefill_tokens, of(e).prefill_gap);
    assert_eq!(got("ollama"), (Some(6), Some(3600), 1));
    assert_eq!(got("llamacpp"), (Some(10), Some(4599), 0));
    assert_eq!(of("claude").prefill_ms, None);
}

#[test]
fn the_report_survives_a_turn_usage_table_without_the_prefill_columns() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    conn.execute_batch(
        "ALTER TABLE turn_usage DROP COLUMN prefill_ms;
         ALTER TABLE turn_usage DROP COLUMN load_ms;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO turn_usage(ts, engine, model, role, input, output, cache_read, cost_micros)
         VALUES (?1, 'codex', 'm', 'chat', 20, 5, 80, 1234)",
        [now],
    )
    .unwrap();
    let rows = usage_report(&conn, None, now).unwrap();
    let r = &rows[0];
    assert_eq!(
        (
            r.input,
            r.cache_read,
            r.cost_micros,
            r.prefill_ms,
            r.prefill_tokens,
            r.prefill_gap
        ),
        (Some(20), Some(80), Some(1234), None, None, 1)
    );
}

#[test]
fn an_openai_compatible_record_without_a_cache_figure_is_a_prefill_gap() {
    let (_dir, _worker, conn) = fixture();
    let now = local(&conn, "");
    let ins = |engine: &str, read: Option<i64>| {
        conn.execute(
            "INSERT INTO turn_usage(ts, engine, model, role, input, output, cache_read, prefill_ms)
             VALUES (?1, ?2, 'm', 'chat', 100, 1, ?3, 10)",
            rusqlite::params![now, engine, read],
        )
        .unwrap();
    };
    ins("llamacpp", Some(900));
    ins("llamacpp", None);
    ins("ollama", None);
    let rows = usage_report(&conn, None, now).unwrap();
    let of = |e: &str| rows.iter().find(|r| r.engine == e).unwrap();
    assert_eq!(
        (
            of("llamacpp").prefill_ms,
            of("llamacpp").prefill_tokens,
            of("llamacpp").prefill_gap
        ),
        (Some(10), Some(1000), 1)
    );
    assert_eq!(
        (
            of("ollama").prefill_ms,
            of("ollama").prefill_tokens,
            of("ollama").prefill_gap
        ),
        (Some(10), Some(100), 0)
    );
}

// ---- the GitHub marker (pane-execution, Resume stays blocked) -------------

fn mark(conversation: Option<i64>) -> StoreCmd {
    StoreCmd::MarkGithubRead {
        pane: pane(),
        conversation,
    }
}

fn marker_rows(conn: &Connection, id: i64) -> Vec<(String, String, String)> {
    conn.prepare(
        "SELECT role, content, status FROM messages
         WHERE conversation_id = ?1 AND role = 'github_read'",
    )
    .unwrap()
    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn read_github(text: &str) -> StoredMessage {
    StoredMessage {
        github_read: true,
        ..user(text)
    }
}

fn resumed_flags(reply: Option<StoreReply>) -> (bool, usize, usize) {
    match reply {
        Some(StoreReply::Resumed {
            github_read,
            skipped,
            messages,
            ..
        }) => (github_read, skipped, messages.len()),
        other => panic!("expected Resumed, got {other:?}"),
    }
}

#[test]
fn the_marker_is_one_complete_empty_row_and_is_idempotent() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(worker.handle(mark(Some(id))), None);
    assert_eq!(worker.handle(mark(Some(id))), None);
    assert_eq!(
        marker_rows(&conn, id),
        vec![("github_read".into(), String::new(), "complete".into())]
    );
}

#[test]
fn the_marker_is_not_listed_not_a_message_and_not_skipped() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(append(id, reply_msg("a", MsgStatus::Complete)));
    worker.handle(mark(Some(id)));
    let rows = listed(worker.handle(list()));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].first, "q");
    assert_eq!(resumed_flags(worker.handle(resume(id))), (true, 0, 2));
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 3, "no schema change");
}

#[test]
fn a_conversation_without_the_marker_resumes_unblocked() {
    let (_dir, mut worker, _conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(resumed_flags(worker.handle(resume(id))), (false, 0, 1));
}

#[test]
fn the_marker_without_an_id_resolves_through_the_pane() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    assert_eq!(worker.handle(mark(None)), None);
    assert_eq!(marker_rows(&conn, id).len(), 1);
}

#[test]
fn a_marker_for_a_missing_conversation_is_a_failed_write() {
    let (_dir, mut worker, _conn) = fixture();
    let reply = worker.handle(mark(Some(4_242)));
    assert!(
        matches!(reply, Some(StoreReply::Failed { .. })),
        "{reply:?}"
    );
}

// A row of a blocked conversation brings the marker in its own transaction.
#[test]
fn a_blocked_row_carries_the_marker_once_in_its_own_transaction() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(append(id, read_github("again")));
    worker.handle(append(id, read_github("and again")));
    assert_eq!(marker_rows(&conn, id).len(), 1);
    assert_eq!(rows(&conn, id).len(), 4);
    let first = created_id(worker.handle(create(read_github("fresh"), vec![])));
    assert_eq!(marker_rows(&conn, first).len(), 1);
}

// The Create path: the marker precedes the first row in the same transaction,
// and a resume from it stays blocked.
#[test]
fn a_create_with_the_marker_stores_it_before_the_first_row_and_resumes_blocked() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(read_github("fresh"), vec![])));
    let order: Vec<(i64, String)> = conn
        .prepare("SELECT seq, role FROM messages WHERE conversation_id = ?1 ORDER BY seq")
        .unwrap()
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        order,
        vec![(1, "github_read".to_owned()), (2, "user".to_owned())]
    );
    assert_eq!(resumed_flags(worker.handle(resume(id))), (true, 0, 1));
}

#[test]
fn deleting_the_conversation_takes_the_marker_and_a_reused_id_starts_clean() {
    let (_dir, mut worker, conn) = fixture();
    let id = created_id(worker.handle(create(user("q"), vec![])));
    worker.handle(mark(Some(id)));
    assert!(matches!(
        worker.handle(delete(id)),
        Some(StoreReply::Deleted { .. })
    ));
    assert_eq!(count(&conn, "messages"), 0);
    let again = created_id(worker.handle(create(user("new"), vec![])));
    assert_eq!(marker_rows(&conn, again), vec![]);
    assert_eq!(resumed_flags(worker.handle(resume(again))), (false, 0, 1));
}

// Round trip on a temporary file: mark, close the store, reopen the same
// file, resume. An older build at schema 3 opens it and skips the row.
#[test]
fn the_block_survives_closing_and_reopening_the_store() {
    let dir = TempDir::new().unwrap();
    let db = db_path(&dir);
    let id = {
        let mut worker = worker_at(&db);
        let id = created_id(worker.handle(create(user("q"), vec![])));
        worker.handle(mark(Some(id)));
        id
    };
    let mut reopened = worker_at(&db);
    assert_eq!(resumed_flags(reopened.handle(resume(id))), (true, 0, 1));
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(&db).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the database stays private");

    let older = crate::runtime::chat_store::open_with(&db, me(), 3).expect("schema 3 opens");
    let unknown: i64 = older
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE role NOT IN ('user', 'assistant')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        unknown, 1,
        "an older build counts it as a row it does not know"
    );
}

// Usage dashboard: `wall_ms` and `started_at` are additive timing columns.
fn timing_rows(conn: &Connection) -> Vec<(i64, Option<i64>, Option<i64>)> {
    conn.prepare("SELECT ts, started_at, wall_ms FROM turn_usage ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_record_stores_wall_time_and_a_start_rounded_down_to_the_second() {
    let (_dir, _worker, mut conn) = fixture();
    let usage = |wall_ms| TurnUsage {
        input: Some(10),
        wall_ms,
        ..TurnUsage::default()
    };
    for wall in [Some(2_500), Some(3_000), Some(0), None] {
        let _ = record_usage(&mut conn, None, ("claude", "chat", None), &usage(wall)).unwrap();
    }
    let rows = timing_rows(&conn);
    let got: Vec<_> = rows
        .iter()
        .map(|(ts, started, wall)| (started.map(|s| ts - s), *wall))
        .collect();
    assert_eq!(
        got,
        [
            (Some(2), Some(2_500)),
            (Some(3), Some(3_000)),
            (Some(0), Some(0)),
            (None, None)
        ]
    );
}

#[test]
fn an_old_usage_table_gains_the_timing_columns_and_keeps_its_rows() {
    let (_dir, _worker, mut conn) = fixture();
    conn.execute_batch(
        "ALTER TABLE turn_usage DROP COLUMN started_at;
         ALTER TABLE turn_usage DROP COLUMN wall_ms;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO turn_usage(ts, engine, model, role, input, output)
         VALUES (1000, 'codex', 'm', 'chat', 20, 5)",
        [],
    )
    .unwrap();
    ensure_usage(&mut conn).unwrap();
    assert_eq!(timing_rows(&conn), [(1000, None, None)]);
    let input: i64 = conn
        .query_row("SELECT input FROM turn_usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(input, 20);
    // Idempotent: a second run adds nothing and fails nowhere.
    ensure_usage(&mut conn).unwrap();
}

#[test]
fn the_day_figures_survive_sums_past_i64() {
    let (_dir, _worker, mut conn) = fixture();
    let usage = TurnUsage {
        input: Some(1),
        output: Some(1),
        cost_micros: Some(1),
        ..TurnUsage::default()
    };
    for _ in 0..2 {
        let _ = record_usage(&mut conn, None, ("claude", "chat", None), &usage).unwrap();
    }
    conn.execute(
        "UPDATE turn_usage SET input = ?1, output = ?1, cost_micros = ?1",
        [i64::MAX],
    )
    .unwrap();
    let (today, cost) = day_figures(&conn, now()).unwrap().0;
    assert_eq!(today, Some(i64::MAX as u64));
    assert_eq!(cost, [("claude".to_owned(), i64::MAX as u64)]);
}

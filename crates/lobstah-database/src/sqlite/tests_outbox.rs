//! The Telegram topic and outbox tables: migrations 17 and 18, the cap, the event key and the cascade.

use super::migrations::MIGRATIONS;
use super::tests_channel_port::{at, chat_thread, enq, mref, tg, to};
use super::*;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::MessageId;
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_tasks::{ChannelCards, ChannelOutbox, ChannelSurfaces, IconDue, SurfaceRow};
use std::fs;
use std::path::PathBuf;

pub(super) struct Scratch(pub(super) PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn scratch(name: &str) -> Scratch {
    let tail = format!("outbox-{name}-{}", std::process::id());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(tail);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

pub(super) fn task(n: u8) -> TaskRecord {
    let id = TaskId::from_bytes([n; 16]);
    TaskRecord {
        short_id: id.short_id(),
        tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
        id,
        title: "t".to_owned(),
        slug: format!("s{n}"),
        origin: "desktop".to_owned(),
        cwd: "/w".to_owned(),
        lifecycle: Lifecycle::Open,
        runtime: Runtime::Starting,
        turn: Turn::New,
        claude_session_id: ClaudeSessionId::parse("00000000-0000-4000-8000-000000000011").unwrap(),
        created_at: "a".to_owned(),
        updated_at: "a".to_owned(),
        runtime_id: None,
        completed_at: None,
        recovery: lobstah_core::state::Recovery::None,
        claude_started: false,
        launch_args: Vec::new(),
    }
}

pub(super) fn open(s: &Scratch) -> (SqliteStore, String) {
    let store = SqliteStore::open(&s.0.join("state.db")).unwrap();
    let t = task(1);
    store.insert_provisional(&t).unwrap();
    (store, t.id.as_str().to_owned())
}

fn one(text: &str) -> Vec<Outgoing> {
    vec![Outgoing::new(text)]
}

#[test]
fn migrations_seventeen_and_eighteen_apply_to_a_version_sixteen_database() {
    let s = scratch("migrate");
    let path = s.0.join("state.db");
    let old = MIGRATIONS[..16].join("\n");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 16;")).unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 26);
    let t = task(2);
    store.insert_provisional(&t).unwrap();
    let id = t.id.as_str();
    assert_eq!(enq(&store, id, "message", &one("hi"), None, false, 1).unwrap().ids.len(), 1);
    assert_eq!(store.surface(&tg(), id).unwrap(), None);
}

#[test]
fn rows_come_back_oldest_first_per_task_and_a_waiting_head_blocks_its_task_only() {
    let s = scratch("heads");
    let (store, a) = open(&s);
    let t2 = task(2);
    store.insert_provisional(&t2).unwrap();
    let b = t2.id.as_str();
    enq(&store, &a, "message", &one("a1"), None, false, 1).unwrap();
    enq(&store, &a, "message", &one("a2"), None, false, 2).unwrap();
    enq(&store, b, "message", &one("b1"), None, false, 3).unwrap();
    let heads = store.outbox_heads_due(&tg(), 10).unwrap();
    assert_eq!(heads.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["a1", "b1"]);
    store.outbox_retry(&tg(), heads[0].id, 1, 99).unwrap();
    let heads = store.outbox_heads_due(&tg(), 10).unwrap();
    assert_eq!(heads.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["b1"]);
    assert_eq!(store.outbox_next_due(&tg()).unwrap(), Some(0));
    store.outbox_mark_sent(&tg(), heads[0].id).unwrap();
    assert_eq!(store.outbox_next_due(&tg()).unwrap(), Some(99));
}

#[test]
fn chunks_share_a_group_and_a_group_drops_together() {
    let s = scratch("group");
    let (store, a) = open(&s);
    let chunks = [Outgoing::new("one"), Outgoing::new("two"), Outgoing::new("three")];
    enq(&store, &a, "message", &chunks, None, false, 1).unwrap();
    enq(&store, &a, "message", &one("next"), None, false, 2).unwrap();
    let head = &store.outbox_heads_due(&tg(), 5).unwrap()[0];
    assert_eq!(store.outbox_drop_group(&tg(), &a, head.group_id).unwrap(), 3);
    assert_eq!(store.outbox_queued(&tg(), &a).unwrap(), 1);
}

#[test]
fn the_event_key_is_unique_and_survives_a_sent_row() {
    let s = scratch("key");
    let (store, a) = open(&s);
    let first = enq(&store, &a, "message", &one("x"), Some("question:1"), false, 1).unwrap();
    assert_eq!(first.ids.len(), 1);
    assert!(enq(&store, &a, "message", &one("y"), Some("question:1"), false, 2).unwrap().ids.is_empty());
    store.outbox_mark_sent(&tg(), first.ids[0]).unwrap();
    assert!(enq(&store, &a, "message", &one("z"), Some("question:1"), false, 3).unwrap().ids.is_empty());
    assert_eq!(store.outbox_queued(&tg(), &a).unwrap(), 0);
}

#[test]
fn the_cap_drops_the_oldest_queued_rows() {
    let s = scratch("cap");
    let (store, a) = open(&s);
    let mut dropped = Vec::new(); // no-mut: filled in the loop
    for n in 0..205_i64 {
        dropped.extend(enq(&store, &a, "message", &one(&format!("m{n}")), None, false, n).unwrap().dropped);
    }
    assert_eq!(dropped.len(), 5);
    assert_eq!(store.outbox_queued(&tg(), &a).unwrap(), OUTBOX_CAP_PER_TASK);
    assert_eq!(store.outbox_heads_due(&tg(), 1000).unwrap()[0].text, "m5");
}

#[test]
fn the_cap_counts_messages_and_never_cuts_a_message_or_a_topic_row() {
    let s = scratch("capgroups");
    let (store, a) = open(&s);
    let three = [Outgoing::new("c1"), Outgoing::new("c2"), Outgoing::new("c3")];
    enq(&store, &a, "message", &three, None, false, 0).unwrap();
    enq(&store, &a, "topic_done", &one("T"), None, false, 1).unwrap();
    let mut dropped = Vec::new(); // no-mut: filled in the loop
    for n in 1..OUTBOX_CAP_PER_TASK {
        let made = enq(&store, &a, "message", &one(&format!("m{n}")), None, false, 2).unwrap();
        dropped.extend(made.dropped);
    }
    assert!(dropped.is_empty(), "199 later messages and the long one make 200: nothing drops");
    let over = enq(&store, &a, "message", &one("last"), None, false, 3).unwrap();
    assert_eq!(over.dropped.len(), 3, "the whole three-chunk message goes, not one chunk");
    let rows = store.outbox_heads_due(&tg(), 10).unwrap();
    assert_eq!(rows[0].kind, "topic_done", "the topic row stays and is now the head");
    assert_eq!(store.outbox_queued(&tg(), &a).unwrap(), OUTBOX_CAP_PER_TASK + 1);
}

#[test]
fn a_farewell_row_outlives_its_task_and_is_its_own_head() {
    let s = scratch("farewell");
    let (store, a) = open(&s);
    let topic =
        SurfaceRow { surface: at(22, 7), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(&a, &topic, 1).unwrap();
    assert!(store.outbox_queue_farewell(&tg(), &a, &Outgoing::new("t"), 5).unwrap());
    // A retried delete queues no second farewell for the same topic.
    assert!(!store.outbox_queue_farewell(&tg(), &a, &Outgoing::new("t"), 6).unwrap());
    store.delete(&TaskId::from_bytes([1; 16])).unwrap();
    let rows = store.outbox_heads_due(&tg(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows.iter().all(|r| r.kind == "farewell" && r.task_id.is_empty() && chat_thread(r) == (22, 7)));
    store.set_outbox_step(&tg(), rows[0].id, 2).unwrap();
    assert_eq!(store.outbox_heads_due(&tg(), 10).unwrap()[0].step, 2);
    assert!(store.set_outbox_step(&tg(), rows[0].id, 3).is_err(), "step is 0 to 2");
    assert_eq!(store.outbox_next_due(&tg()).unwrap(), Some(0));
}

#[test]
fn a_task_with_no_topic_queues_no_farewell() {
    let s = scratch("nofarewell");
    let (store, a) = open(&s);
    assert!(!store.outbox_queue_farewell(&tg(), &a, &Outgoing::new("t"), 5).unwrap());
    assert!(store.outbox_heads_due(&tg(), 10).unwrap().is_empty());
}

#[test]
fn the_recreate_time_is_stored() {
    let s = scratch("okat");
    let (store, a) = open(&s);
    let topic =
        SurfaceRow { surface: at(22, 7), title: "t".to_owned(), closed: false, created_at: 9, recreate_ok_at: -1 };
    store.save_surface(&a, &topic, 9).unwrap();
    store.set_surface_recreate_ok_at(&tg(), &a, 60_009, 10).unwrap();
    let got = store.surface(&tg(), &a).unwrap().unwrap();
    assert_eq!((got.created_at, got.recreate_ok_at), (9, 60_009));
}

#[test]
fn the_outbox_keeps_only_the_redacted_text() {
    let s = scratch("redacted");
    let (store, a) = open(&s);
    enq(&store, &a, "message", &one("Bearer abcdef0123456789abcdef"), None, true, 1).unwrap();
    let row = &store.outbox_heads_due(&tg(), 5).unwrap()[0];
    assert!(!row.text.contains("abcdef0123"));
    assert!(row.alert);
}

#[test]
fn topic_rows_round_trip_and_cascade_with_the_task() {
    let s = scratch("cascade");
    let (store, a) = open(&s);
    let topic =
        SurfaceRow { surface: at(22, 7), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(&a, &topic, 1).unwrap();
    store.set_surface_title(&tg(), &a, "u", 2).unwrap();
    store.set_surface_closed(&tg(), &a, true, 3).unwrap();
    assert_eq!(store.surface(&tg(), &a).unwrap(), Some(SurfaceRow { title: "u".to_owned(), closed: true, ..topic }));
    enq(&store, &a, "message", &one("x"), Some("k"), false, 1).unwrap();
    store.delete(&TaskId::from_bytes([1; 16])).unwrap();
    assert_eq!(store.surface(&tg(), &a).unwrap(), None);
    assert_eq!(store.outbox_queued(&tg(), &a).unwrap(), 0);
    assert!(enq(&store, &a, "message", &one("x"), None, false, 1).is_err());
}

#[test]
fn the_task_title_is_readable_for_a_topic_without_a_row() {
    let s = scratch("title");
    let (store, a) = open(&s);
    assert_eq!(store.task_title(&a).unwrap(), Some(("t".to_owned(), "OPEN".to_owned())));
    assert_eq!(store.task_title("none").unwrap(), None);
}

#[test]
fn a_thread_finds_its_task_and_a_direct_reply_has_no_task() {
    let dir = scratch("thread");
    let store = SqliteStore::open(&dir.0.join("t.db")).unwrap();
    let t = task(7);
    store.insert_provisional(&t).unwrap();
    let topic =
        SurfaceRow { surface: at(22, 501), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(t.id.as_str(), &topic, 1).unwrap();
    assert_eq!(store.task_of_thread(&at(22, 501)).unwrap().as_deref(), Some(t.id.as_str()));
    assert_eq!(store.task_of_thread(&at(22, 502)).unwrap(), None);
    assert_eq!(store.task_of_thread(&at(23, 501)).unwrap(), None);
    store.outbox_enqueue_direct(&to(22, 501), &Outgoing::new("fixed"), 5).unwrap();
    let rows = store.outbox_heads_due(&tg(), 10).unwrap();
    assert_eq!((rows.len(), rows[0].task_id.as_str(), chat_thread(&rows[0])), (1, "", (22, 501)));
    assert_eq!((rows[0].kind.as_str(), rows[0].text.as_str()), ("message", "fixed"));
    store.delete(&t.id).unwrap();
    assert_eq!(store.outbox_heads_due(&tg(), 10).unwrap().len(), 1);
}

#[test]
fn a_card_is_taken_once_and_only_for_its_own_message() {
    let s = scratch("cards-take");
    let (store, task) = open(&s);
    let id = store.card_create(&task, "run", &at(5, 7), "[\"a\",\"b\"]", 1).unwrap();
    assert_eq!(store.card(&tg(), id).unwrap().unwrap().message, None);
    store.card_set_message(&tg(), id, &MessageId::from_number(90)).unwrap();
    for (chat, thread, msg) in [(6, 7, 90), (5, 8, 90), (5, 7, 91)] {
        assert_eq!(store.card_take(id, &mref(chat, thread, msg)).unwrap(), None);
    }
    assert_eq!(store.card(&tg(), id).unwrap().unwrap().state, "open");
    let taken = store.card_take(id, &mref(5, 7, 90)).unwrap().unwrap();
    assert_eq!((taken.payload.as_str(), taken.state.as_str()), ("[\"a\",\"b\"]", "used"));
    assert_eq!(store.card_take(id, &mref(5, 7, 90)).unwrap(), None);
    assert_eq!(store.card_take(id + 1, &mref(5, 7, 90)).unwrap(), None);
}

#[test]
fn an_unsent_card_cannot_be_taken() {
    let s = scratch("cards-unsent");
    let (store, task) = open(&s);
    let id = store.card_create(&task, "run", &at(5, 7), "[]", 1).unwrap();
    assert_eq!(store.card_take(id, &mref(5, 7, 0)).unwrap(), None);
}

#[test]
fn the_newest_open_card_and_the_cancel() {
    let s = scratch("cards-cancel");
    let (store, task) = open(&s);
    assert_eq!(store.card_latest_open(&tg(), &task, "run").unwrap(), None);
    let a = store.card_create(&task, "run", &at(5, 7), "[]", 1).unwrap();
    let b = store.card_create(&task, "run", &at(5, 7), "[]", 2).unwrap();
    let other = store.card_create(&task, "reopen", &at(5, 7), "x", 3).unwrap();
    assert_eq!(store.card_latest_open(&tg(), &task, "run").unwrap().unwrap().id, b);
    let gone = store.card_cancel_open(&tg(), &task, "run").unwrap();
    assert_eq!(gone.iter().map(|c| c.id).collect::<Vec<_>>().len(), 2);
    assert_eq!(store.card(&tg(), a).unwrap().unwrap().state, "cancelled");
    assert_eq!(store.card(&tg(), other).unwrap().unwrap().state, "open");
    assert_eq!(store.card_latest_open(&tg(), &task, "run").unwrap(), None);
    store.card_set_message(&tg(), a, &MessageId::from_number(1)).unwrap();
    assert_eq!(store.card_take(a, &mref(5, 7, 1)).unwrap(), None);
}

#[test]
fn a_card_row_keeps_its_keyboard_and_a_delete_removes_the_card() {
    let s = scratch("cards-row");
    let (store, task) = open(&s);
    let id = store.card_create(&task, "run", &at(5, 7), "[]", 1).unwrap();
    store.outbox_enqueue_card(&to(5, 7), &Outgoing::new("Tap."), "[[{\"text\":\"a\"}]]", id, 2).unwrap();
    let row = store.outbox_heads_due(&tg(), 10).unwrap().remove(0);
    let got = store.outbox_row_card(&tg(), row.id).unwrap().unwrap();
    assert_eq!((got.card_id, got.keyboard.as_str()), (id, "[[{\"text\":\"a\"}]]"));
    store.outbox_enqueue_direct(&to(5, 7), &Outgoing::new("plain"), 3).unwrap();
    assert_eq!(store.outbox_row_card(&tg(), row.id + 1).unwrap(), None);
    store.delete(&TaskId::from_bytes([1; 16])).unwrap();
    assert_eq!(store.card(&tg(), id).unwrap(), None);
}

#[test]
fn only_open_unclosed_topics_of_working_or_starting_tasks_are_listed() {
    let s = scratch("working");
    let (store, task) = open(&s);
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), []);
    let topic =
        SurfaceRow { surface: at(5, 7), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(&task, &topic, 1).unwrap();
    let set = |sql: &str| store.conn.lock().unwrap().execute(sql, []).unwrap();
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [at(5, 7)], "starting");
    set("UPDATE tasks SET runtime = 'LIVE', turn = 'WAITING'");
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [], "live and waiting");
    set("UPDATE tasks SET turn = 'WORKING'");
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [at(5, 7)], "working");
    assert_eq!(store.surfaces_working(&tg(), 0).unwrap(), [], "limit");
    set("UPDATE tasks SET runtime = 'INTERRUPTED'");
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [], "interrupted");
    set("UPDATE tasks SET runtime = 'LIVE', lifecycle = 'DONE'");
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [], "done");
    set("UPDATE tasks SET lifecycle = 'OPEN'");
    set("UPDATE channel_surfaces SET closed = 1");
    assert_eq!(store.surfaces_working(&tg(), 5).unwrap(), [], "closed");
}

#[test]
fn the_icon_column_follows_the_state_and_a_new_topic_forgets_it() {
    use lobstah_core::channel::icon::icon_for;
    use lobstah_core::state::Turn;
    use lobstah_core::task::Lifecycle;
    let s = scratch("icon");
    let (store, task) = open(&s);
    let topic =
        SurfaceRow { surface: at(5, 7), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(&task, &topic, 1).unwrap();
    let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
    for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
        for t in turns {
            let sql = format!("UPDATE tasks SET lifecycle = '{}', turn = '{}'", l.as_str(), t.as_str());
            store.conn.lock().unwrap().execute(&sql, []).unwrap();
            let want = icon_for(l, t);
            let due = store.icons_due(&tg(), 5).unwrap();
            let one_due = IconDue { task_id: task.clone(), surface: at(5, 7), icon: want, unknown: true };
            assert_eq!(due, [one_due], "{l:?} {t:?} unknown");
            store.set_icon(&tg(), &task, want).unwrap();
            assert_eq!(store.icons_due(&tg(), 5).unwrap(), [], "{l:?} {t:?} set");
            store.save_surface(&task, &topic, 2).unwrap();
        }
    }
}

#[test]
fn the_sql_and_shows_activity_agree() {
    use lobstah_core::channel::typing::shows_activity;
    use lobstah_core::state::{Runtime, Turn};
    use lobstah_core::task::Lifecycle;
    let s = scratch("agree");
    let (store, task) = open(&s);
    let topic =
        SurfaceRow { surface: at(5, 7), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.save_surface(&task, &topic, 1).unwrap();
    let lifecycles = [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived];
    let runtimes = [Runtime::Starting, Runtime::Live, Runtime::Paused, Runtime::Interrupted, Runtime::None];
    let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
    for l in lifecycles {
        for r in runtimes {
            for t in turns {
                let sql = format!(
                    "UPDATE tasks SET lifecycle = '{}', runtime = '{}', turn = '{}'",
                    l.as_str(),
                    r.as_str(),
                    t.as_str()
                );
                store.conn.lock().unwrap().execute(&sql, []).unwrap();
                let listed = !store.surfaces_working(&tg(), 5).unwrap().is_empty();
                assert_eq!(listed, shows_activity(l, r, t), "{l:?} {r:?} {t:?}");
            }
        }
    }
}

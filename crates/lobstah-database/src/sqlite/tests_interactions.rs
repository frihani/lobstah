//! The `interactions` table: first response wins, expiry, cancel and cascade.

use super::tests_channel_port::{chat_thread, tg};
use super::*;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{AreaId, MessageId, ThreadId};
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_tasks::{ChannelInteractionEnds, ChannelInteractions, ChannelOutbox, NewInteraction};
use std::fs;
use std::path::PathBuf;

pub(super) struct Scratch(pub(super) PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn open(name: &str) -> (Scratch, SqliteStore, String) {
    let tail = format!("inter-{name}-{}", std::process::id());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(tail);
    fs::create_dir_all(&dir).unwrap();
    let store = SqliteStore::open(&dir.join("state.db")).unwrap();
    let id = TaskId::from_bytes([1; 16]);
    let record = TaskRecord {
        short_id: id.short_id(),
        tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
        id,
        title: "t".to_owned(),
        slug: "s1".to_owned(),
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
    };
    store.insert_provisional(&record).unwrap();
    (Scratch(dir), store, record.id.as_str().to_owned())
}

fn ask(store: &SqliteStore, task: &str, expires_at: i64) -> i64 {
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at,
    };
    store.interaction_open_permission(&new, &Outgoing::new("Claude asks"), |id| format!("k{id}")).unwrap()
}

#[test]
fn the_first_resolve_wins_and_a_second_loses() {
    let (_s, store, task) = open("first");
    let id = ask(&store, &task, 1000);
    assert!(store.interaction_resolve(id, "allow", "telegram", 200).unwrap());
    assert!(!store.interaction_resolve(id, "deny", "telegram", 201).unwrap());
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.answer.as_deref()), ("resolved", Some("allow")));
}

#[test]
fn a_resolve_after_the_expiry_loses_and_marks_expired() {
    let (_s, store, task) = open("late");
    let id = ask(&store, &task, 1000);
    assert!(!store.interaction_resolve(id, "allow", "telegram", 1000).unwrap());
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.answer), ("expired", None));
}

fn ask_question(store: &SqliteStore, task: &str, expires_at: i64) -> i64 {
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at,
    };
    let payload = r#"[{"label":"a","description":""},{"label":"b","description":"x"}]"#;
    store.interaction_open_question(&new, payload, &Outgoing::new("Claude asks:"), |id| format!("k{id}")).unwrap()
}

#[test]
fn a_question_resolve_sets_the_choice_once_and_a_second_loses() {
    let (_s, store, task) = open("qfirst");
    let id = ask_question(&store, &task, 1000);
    assert_eq!(store.interaction_option_count(id).unwrap(), Some(2));
    assert!(store.interaction_resolve_choice(id, 1, "telegram", 200).unwrap());
    assert!(!store.interaction_resolve_choice(id, 0, "telegram", 201).unwrap());
    assert_eq!(store.interaction_choice(id).unwrap(), Some(1));
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.kind.as_str(), row.state.as_str(), row.answer), ("question", "resolved", None));
}

#[test]
fn an_index_outside_the_options_is_refused_before_the_write() {
    let (_s, store, task) = open("qrange");
    let id = ask_question(&store, &task, 1000);
    assert!(!store.interaction_resolve_choice(id, 2, "telegram", 200).unwrap());
    assert!(!store.interaction_resolve_choice(id, -1, "telegram", 200).unwrap());
    assert_eq!(store.interaction(&tg(), id).unwrap().unwrap().state, "pending");
    assert!(store.interaction_resolve_choice(id, 0, "telegram", 201).unwrap());
}

#[test]
fn a_late_question_resolve_loses_and_a_permission_has_no_option_count() {
    let (_s, store, task) = open("qlate");
    let id = ask_question(&store, &task, 1000);
    assert!(!store.interaction_resolve_choice(id, 0, "telegram", 1000).unwrap());
    assert_eq!(store.interaction(&tg(), id).unwrap().unwrap().state, "expired");
    let perm = ask(&store, &task, 1000);
    assert_eq!(store.interaction_option_count(perm).unwrap(), None);
    assert!(!store.interaction_resolve_choice(perm, 0, "telegram", 200).unwrap());
}

#[test]
fn a_cancelled_interaction_cannot_be_resolved_and_ids_are_not_reused() {
    let (_s, store, task) = open("cancel");
    let a = ask(&store, &task, 1000);
    assert_eq!(store.interaction_cancel_task(&tg(), &task, 150).unwrap(), 1);
    assert!(!store.interaction_resolve(a, "allow", "telegram", 200).unwrap());
    let b = ask(&store, &task, 1000);
    assert!(b > a);
    assert_eq!(store.interaction_cancel_all(&tg(), 300).unwrap(), 1);
    assert_eq!(store.interaction(&tg(), b).unwrap().unwrap().state, "cancelled");
}

#[test]
fn the_card_row_is_queued_with_its_keyboard_and_the_interaction_goes_with_the_task() {
    let (_s, store, task) = open("cascade");
    let id = ask(&store, &task, 1000);
    let card = store.outbox_heads_due(&tg(), i64::MAX).unwrap();
    assert_eq!(card.len(), 1);
    assert!(card[0].alert);
    assert_eq!(store.interaction_row_card(&tg(), card[0].id).unwrap(), Some((id, format!("k{id}"))));
    assert_eq!(store.interaction_expire_due(&tg(), 5000).unwrap(), 1);
    assert_eq!(store.interaction(&tg(), id).unwrap().unwrap().state, "expired");
    store.delete(&TaskId::from_bytes([1; 16])).unwrap();
    assert_eq!(store.interaction(&tg(), id).unwrap(), None);
}

#[test]
fn a_question_note_is_a_cancelled_question_row_with_one_plain_message() {
    let (_s, store, task) = open("qnote");
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: &task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at: 100,
    };
    let id = store.interaction_note_question(&new, &Outgoing::new("Claude asks a question in the terminal:")).unwrap();
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.kind.as_str(), row.state.as_str(), row.answer), ("question", "cancelled", None));
    assert!(!store.interaction_resolve_choice(id, 0, "telegram", 101).unwrap());
    assert_eq!(store.interaction(&tg(), id).unwrap().unwrap().state, "cancelled");
    let queued = store.outbox_heads_due(&tg(), i64::MAX).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(store.interaction_row_card(&tg(), queued[0].id).unwrap(), None);
    assert!(store.outbox_row_card(&tg(), queued[0].id).unwrap().is_none());
    assert_eq!(chat_thread(&queued[0]), (5, 7));
}

#[test]
fn a_plan_resolves_only_as_a_plan_with_allow_or_deny_and_cancel_covers_it() {
    let (_s, store, task) = open("plan");
    let plan_at = |expires_at| {
        let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
        let new = NewInteraction {
            channel: &chan,
            task_id: &task,
            session_id: "s",
            area: Some(&a5),
            thread: Some(&t7),
            now_ms: 100,
            expires_at,
        };
        store
            .interaction_open_plan(&new, &Outgoing::new("Claude asks to approve a plan:"), |id| format!("k{id}"))
            .unwrap()
    };
    let (plan, generic) = (plan_at(1000), ask(&store, &task, 1000));
    assert!(!store.interaction_resolve_plan(generic, "allow", "telegram", 200).unwrap());
    assert_eq!(store.interaction(&tg(), generic).unwrap().unwrap().state, "pending");
    assert!(!store.interaction_resolve_plan(plan, "always", "telegram", 200).unwrap());
    assert!(store.interaction_resolve_plan(plan, "deny", "telegram", 200).unwrap());
    assert!(!store.interaction_resolve_plan(plan, "allow", "telegram", 201).unwrap());
    let row = store.interaction(&tg(), plan).unwrap().unwrap();
    assert_eq!((row.kind.as_str(), row.state.as_str(), row.answer.as_deref()), ("plan", "resolved", Some("deny")));
    let late = plan_at(150);
    assert!(!store.interaction_resolve_plan(late, "allow", "telegram", 200).unwrap());
    assert_eq!(store.interaction(&tg(), late).unwrap().unwrap().state, "expired");
    let open = plan_at(1000);
    assert!(store.interaction_cancel_task(&tg(), &task, 300).unwrap() >= 1);
    assert_eq!(store.interaction(&tg(), open).unwrap().unwrap().state, "cancelled");
}

#[test]
fn a_plan_note_is_a_cancelled_plan_row_with_one_plain_message() {
    let (_s, store, task) = open("plannote");
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: &task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at: 100,
    };
    let id =
        store.interaction_note_plan(&new, &Outgoing::new("Claude asks to approve a plan in the terminal.")).unwrap();
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.kind.as_str(), row.state.as_str()), ("plan", "cancelled"));
    assert!(!store.interaction_resolve_plan(id, "allow", "telegram", 101).unwrap());
}

#[test]
fn a_note_is_a_cancelled_row_with_one_plain_message_and_nothing_to_tap() {
    let (_s, store, task) = open("note");
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: &task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at: 100,
    };
    let id = store.interaction_note_permission(&new, &Outgoing::new("Claude asks in the terminal")).unwrap();
    let row = store.interaction(&tg(), id).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.answer), ("cancelled", None));
    assert!(!store.interaction_resolve(id, "allow", "telegram", 101).unwrap());
    let queued = store.outbox_heads_due(&tg(), i64::MAX).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(store.interaction_row_card(&tg(), queued[0].id).unwrap(), None);
    assert_eq!(chat_thread(&queued[0]), (5, 7));
}

#[test]
fn an_ended_card_is_taken_once_and_a_resolved_card_never() {
    let (_s, store, task) = open("ended");
    let make = |expires_at| {
        let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
        let new = NewInteraction {
            channel: &chan,
            task_id: &task,
            session_id: "s",
            area: Some(&a5),
            thread: Some(&t7),
            now_ms: 100,
            expires_at,
        };
        let id = store.interaction_open_permission(&new, &Outgoing::new("Claude asks"), |id| format!("k{id}")).unwrap();
        store.interaction_set_message(id, &MessageId::from_number(900 + id)).unwrap();
        id
    };
    let (expired, resolved, pending) = (make(1000), make(100_000), make(100_000));
    assert!(store.interaction_resolve(resolved, "allow", "telegram", 150).unwrap());
    let taken = store.interaction_take_ended(&tg(), 2000).unwrap();
    assert_eq!(taken.iter().map(|r| (r.id, r.state.as_str())).collect::<Vec<_>>(), [(expired, "expired")]);
    assert!(store.interaction_take_ended(&tg(), 3000).unwrap().is_empty());
    assert_eq!(store.interaction_cancel_task(&tg(), &task, 4000).unwrap(), 1);
    let again = store.interaction_take_ended(&tg(), 4001).unwrap();
    assert_eq!(again.iter().map(|r| (r.id, r.state.as_str())).collect::<Vec<_>>(), [(pending, "cancelled")]);
    assert!(store.interaction_take_ended(&tg(), 4002).unwrap().is_empty());
}

pub(super) fn ended_card(store: &SqliteStore, task: &str, n: i64, expires_at: i64) -> i64 {
    let (chan, a5, t7) = (tg(), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &chan,
        task_id: task,
        session_id: "s",
        area: Some(&a5),
        thread: Some(&t7),
        now_ms: 100,
        expires_at,
    };
    let id = store.interaction_open_permission(&new, &Outgoing::new("Claude asks"), |id| format!("k{id}")).unwrap();
    store.interaction_set_message(id, &MessageId::from_number(900 + n)).unwrap();
    id
}

#[test]
fn a_card_that_ended_before_the_window_is_never_taken() {
    let (_s, store, task) = open("window");
    let old = ended_card(&store, &task, 1, 1000);
    assert_eq!(store.interaction_cancel_task(&tg(), &task, 2000).unwrap(), 1);
    let now = 2000 + super::interactions_end::ENDED_WINDOW_MS + 1;
    assert!(store.interaction_take_ended(&tg(), now).unwrap().is_empty());
    assert!(store.interaction_take_ended(&tg(), now + 1).unwrap().is_empty());
    assert_eq!(store.interaction(&tg(), old).unwrap().unwrap().state, "cancelled");
}

#[test]
fn one_call_takes_at_most_the_limit_and_the_rest_wait() {
    let (_s, store, task) = open("limit");
    let ids: Vec<i64> = (0..5).map(|n| ended_card(&store, &task, n, 1000)).collect();
    let first = store.interaction_take_ended(&tg(), 2000).unwrap();
    assert_eq!(first.iter().map(|r| r.id).collect::<Vec<_>>(), ids[..3]);
    let second = store.interaction_take_ended(&tg(), 2001).unwrap();
    assert_eq!(second.iter().map(|r| r.id).collect::<Vec<_>>(), ids[3..]);
    assert!(store.interaction_take_ended(&tg(), 2002).unwrap().is_empty());
}

#[test]
fn a_tap_after_the_take_does_not_resolve_an_ended_card() {
    let (_s, store, task) = open("tapafter");
    let id = ended_card(&store, &task, 1, 1000);
    assert_eq!(store.interaction_take_ended(&tg(), 2000).unwrap().len(), 1);
    assert!(!store.interaction_resolve(id, "allow", "telegram", 2001).unwrap());
    assert_eq!(store.interaction(&tg(), id).unwrap().unwrap().state, "expired");
}

#[test]
fn a_hand_over_cancels_only_a_pending_row_once_and_the_take_names_it() {
    let (_s, store, task) = open("handover");
    let pending = ended_card(&store, &task, 1, 100_000);
    let tapped = ended_card(&store, &task, 2, 100_000);
    assert!(store.interaction_resolve(tapped, "allow", "telegram", 150).unwrap());
    assert!(!store.interaction_hand_over(tapped, 200).unwrap());
    assert_eq!(store.interaction(&tg(), tapped).unwrap().unwrap().state, "resolved");
    assert!(store.interaction_hand_over(pending, 300).unwrap());
    assert!(!store.interaction_hand_over(pending, 400).unwrap());
    assert_eq!(store.interaction(&tg(), pending).unwrap().unwrap().state, "cancelled");
    assert!(!store.interaction_resolve(pending, "allow", "telegram", 500).unwrap());
    let taken = store.interaction_take_ended(&tg(), 600).unwrap();
    assert_eq!(taken.iter().map(|r| (r.id, r.state.as_str())).collect::<Vec<_>>(), [(pending, "handover")]);
    assert!(store.interaction_take_ended(&tg(), 601).unwrap().is_empty());
}

#[test]
fn a_turn_end_cancel_keeps_the_plain_cancelled_state_in_the_take() {
    let (_s, store, task) = open("plaincancel");
    let id = ended_card(&store, &task, 1, 100_000);
    assert_eq!(store.interaction_cancel_task(&tg(), &task, 300).unwrap(), 1);
    let taken = store.interaction_take_ended(&tg(), 400).unwrap();
    assert_eq!(taken.iter().map(|r| (r.id, r.state.as_str())).collect::<Vec<_>>(), [(id, "cancelled")]);
}

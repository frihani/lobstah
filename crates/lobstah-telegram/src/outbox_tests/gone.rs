//! A gone topic is replaced at most once per attempt and once per minute. A farewell never creates a topic.

use super::*;

const GONE: &str = "Bad Request: message thread not found";

fn gone() -> (&'static str, Reply) {
    ("sendMessage", Ok(env_err(400, GONE, None)))
}

fn sent_ok() -> (&'static str, Reply) {
    ("sendMessage", Ok(env_ok(&json!({"message_id": 1}))))
}

fn creates(r: &Run) -> usize {
    r.methods().iter().filter(|m| *m == "createForumTopic").count()
}

#[test]
fn two_gone_replies_in_a_row_make_one_topic_and_drop_the_message() {
    let s = Setup {
        script: vec![gone(), gone()],
        topics: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "c1"), row(2, "A", 1, "c2"), row(3, "A", 3, "next")])
    };
    let r = drive(s);
    assert_eq!(creates(&r), 1);
    let sent: Vec<(String, i64)> = r.sends().into_iter().map(|(t, th, _)| (t, th)).collect();
    assert_eq!(sent, [("c1".to_owned(), 5), ("c1".to_owned(), 101), ("next".to_owned(), 101)]);
    assert_eq!(r.queued(), 0);
    assert_eq!(r.logs, ["telegram: row 1 of task A dropped: topic gone again"]);
}

#[test]
fn a_replacement_that_was_never_confirmed_is_not_replaced() {
    let s = Setup {
        script: vec![gone(), gone(), gone()],
        topics: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2")])
    };
    let r = drive(s);
    assert_eq!(creates(&r), 1);
    assert_eq!(r.logs.len(), 2);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_gone_topic_made_in_the_same_attempt_is_not_replaced() {
    let s = Setup { script: vec![gone()], ..setup(vec![row(1, "A", 1, "m1")]) };
    let r = drive(s);
    assert_eq!(creates(&r), 1);
    assert_eq!(r.sends().len(), 1);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_gone_edit_and_a_gone_flip_make_one_topic() {
    let s = Setup {
        script: vec![
            ("editForumTopic", Ok(env_err(400, "Bad Request: TOPIC_ID_INVALID", None))),
            ("closeForumTopic", Ok(env_err(400, "Bad Request: message thread not found", None))),
        ],
        topics: vec![("A", 5)],
        ..setup(vec![topic_row(1, "A", Phase::Archived, "New")])
    };
    let r = drive(s);
    assert_eq!(creates(&r), 1);
    assert_eq!(r.queued(), 0);
    assert_eq!(r.store.topic("A").unwrap().unwrap().thread_id, 101);
    assert_eq!(r.logs, ["telegram: row 1 of task A dropped: topic gone again"]);
}

/// A gone reply, a confirmed send to the replacement, then `fails` server errors for the next row and a gone reply.
fn later_gone(fails: usize) -> Run {
    let mut script = vec![gone(), sent_ok()]; // no-mut: extended below
    script.extend((0..fails).map(|_| ("sendMessage", Ok(server_error()))));
    script.push(gone());
    let s =
        Setup { script, topics: vec![("A", 5)], naps: 3000, ..setup(vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2")]) };
    drive(s)
}

#[test]
fn a_later_gone_signal_after_a_confirmed_send_makes_one_more_topic() {
    let r = later_gone(6);
    assert_eq!(creates(&r), 2);
    assert_eq!(r.store.topic("A").unwrap().unwrap().thread_id, 102);
    assert_eq!(r.queued(), 0);
}

#[test]
fn the_create_interval_holds_at_sixty_seconds() {
    let r = later_gone(2);
    assert_eq!(creates(&r), 1, "a gone topic 3 s after its replacement is not replaced");
    assert!(r.logs.iter().any(|l| l == "telegram: row 2 of task A dropped: topic gone, no new one yet"));
    let times = r.times("createForumTopic");
    assert_eq!(times.len(), 1);
    let r = later_gone(6);
    let t = r.times("createForumTopic");
    assert!(t[1] - t[0] >= RECREATE_GAP_MS, "{t:?}");
}

fn farewell_row(step: u32) -> OutboxRow {
    OutboxRow {
        kind: RowKind::Farewell,
        chat_id: 22,
        thread_id: 7,
        step,
        ..row(1, "", 1, "Fix Bearer abcdef0123456789abcdef")
    }
}

#[test]
fn a_farewell_says_it_relabels_with_the_wastebasket_and_closes() {
    let r = drive(setup(vec![farewell_row(0)]));
    assert_eq!(r.methods(), ["sendMessage", "editForumTopic", "closeForumTopic"]);
    assert_eq!(r.sends(), [("This task was deleted.".to_owned(), 7, true)]);
    let calls = r.fake.calls.borrow();
    assert_eq!(calls[1].1["name"], "\u{1F5D1} Fix Bearer [redacted]");
    assert_eq!(calls[2].1["message_thread_id"], 7);
    drop(calls);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_farewell_to_a_gone_topic_drops_quietly_and_makes_no_topic() {
    for method in ["sendMessage", "editForumTopic", "closeForumTopic"] {
        let script = vec![(method, Ok(env_err(400, "Bad Request: message thread not found", None)))];
        let r = drive(Setup { script, ..setup(vec![farewell_row(0)]) });
        assert_eq!(creates(&r), 0, "{method}");
        assert!(!r.methods().iter().any(|m| m.starts_with("delete")));
        assert_eq!(r.queued(), 0, "{method}");
    }
}

#[test]
fn a_farewell_resumes_after_the_calls_that_are_done_and_a_refused_message_does_not_stop_it() {
    let r = drive(setup(vec![farewell_row(1)]));
    assert_eq!(r.methods(), ["editForumTopic", "closeForumTopic"]);
    let refused = vec![("sendMessage", Ok(env_err(400, "Bad Request: chat not found", None)))];
    let r = drive(Setup { script: refused, ..setup(vec![farewell_row(0)]) });
    assert_eq!(r.methods(), ["sendMessage", "editForumTopic", "closeForumTopic"]);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_failed_farewell_call_retries_and_keeps_its_step() {
    let script = vec![("editForumTopic", Ok(server_error()))];
    let r = drive(Setup { script, ..setup(vec![farewell_row(0)]) });
    assert_eq!(r.methods(), ["sendMessage", "editForumTopic", "editForumTopic", "closeForumTopic"]);
    assert_eq!(r.queued(), 0);
}

const SAID: &str = "The old topic was gone. This topic replaces it.";

fn edit_gone() -> (&'static str, Reply) {
    ("editForumTopic", Ok(env_err(400, "Bad Request: TOPIC_ID_INVALID", None)))
}

/// A reopen drops the tick first, so the edit meets the gone topic. An archived task is closed, a done one is not.
#[test]
fn reopening_a_gone_topic_makes_one_new_topic_and_says_so() {
    for (closed, what) in [(true, "archived"), (false, "done")] {
        let s = Setup {
            script: vec![edit_gone()],
            topics: vec![("A", 5)],
            closed,
            topic_title: "\u{2713} T",
            ..setup(vec![topic_row(1, "A", Phase::Active, "T")])
        };
        let r = drive(s);
        assert_eq!(creates(&r), 1, "{what}");
        assert_eq!(r.sends(), [(SAID.to_owned(), 101, true)], "{what}");
        assert_eq!(r.methods(), ["editForumTopic", "createForumTopic", "sendMessage"], "{what}");
        assert_eq!(r.queued(), 0, "{what}");
    }
}

#[test]
fn a_rename_of_a_done_topic_that_is_gone_makes_a_topic_and_says_nothing() {
    let s = Setup {
        script: vec![edit_gone()],
        topics: vec![("A", 5)],
        topic_title: "\u{2713} T",
        ..setup(vec![topic_row(1, "A", Phase::Done, "U")])
    };
    let r = drive(s);
    assert_eq!((creates(&r), r.sends().len(), r.queued()), (1, 0, 0));
}

#[test]
fn an_untrusted_replacement_is_replaced_by_a_topic_trigger_after_a_minute_and_by_text_never() {
    let rename = || topic_row(1, "A", Phase::Active, "U");
    let trigger = |start_ms| Setup {
        script: vec![edit_gone()],
        topics: vec![("A", 5)],
        ok_at: -1,
        start_ms,
        ..setup(vec![rename()])
    };
    let r = drive(trigger(61_000));
    assert_eq!((creates(&r), r.queued()), (1, 0));
    let r = drive(trigger(30_000));
    assert_eq!((creates(&r), r.queued()), (0, 0));
    assert_eq!(r.logs, ["telegram: row 1 of task A dropped: topic gone, no new one yet"]);
    let text = Setup {
        script: vec![gone()],
        topics: vec![("A", 5)],
        ok_at: -1,
        start_ms: 61_000,
        ..setup(vec![row(1, "A", 1, "m")])
    };
    let r = drive(text);
    assert_eq!((creates(&r), r.queued()), (0, 0));
    assert_eq!(r.logs, ["telegram: row 1 of task A dropped: topic gone, no new one yet"]);
}

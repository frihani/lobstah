//! More send loop cases: limits, drops, gone topics, topic rows.

use super::*;

#[test]
fn the_attempt_limit_and_the_age_limit_drop_a_row_with_one_id_only_log_line() {
    let old = OutboxRow { attempts: MAX_ATTEMPTS, ..row(1, "A", 1, "SECRET TEXT") };
    let r = drive(Setup { topics: vec![("A", 5)], ..setup(vec![old]) });
    assert!(r.sends().is_empty());
    assert_eq!(r.logs, ["telegram: row 1 of task A dropped: limit reached"]);
    let s = Setup { start_ms: MAX_AGE_MS + 1, topics: vec![("A", 5)], ..setup(vec![row(1, "A", 1, "SECRET TEXT")]) };
    let r = drive(s);
    assert!(r.sends().is_empty());
    assert_eq!(r.queued(), 0);
    assert!(r.logs.iter().all(|l| !l.contains("SECRET")));
}

#[test]
fn a_400_drops_the_chunk_and_the_rest_of_its_message_only() {
    let s = Setup {
        script: vec![("sendMessage", Ok(env_err(400, "Bad Request: chat not found", None)))],
        topics: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "c1"), row(2, "A", 1, "c2"), row(3, "A", 1, "c3"), row(4, "A", 4, "next")])
    };
    let r = drive(s);
    let texts: Vec<String> = r.sends().into_iter().map(|(t, _, _)| t).collect();
    assert_eq!(texts, ["c1", "next"]);
    assert_eq!(r.logs[0], "telegram: row 1 of task A dropped: rejected, code 400");
}

#[test]
fn one_gone_topic_gives_one_new_topic_for_all_waiting_rows() {
    let s = Setup {
        script: vec![("sendMessage", Ok(env_err(400, "Bad Request: message thread not found", None)))],
        topics: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2"), row(3, "A", 3, "m3")])
    };
    let r = drive(s);
    assert_eq!(r.methods().iter().filter(|m| *m == "createForumTopic").count(), 1);
    let threads: Vec<i64> = r.sends().into_iter().map(|(_, t, _)| t).collect();
    assert_eq!(threads, [5, 101, 101, 101]);
    assert_eq!(r.store.topic("A").unwrap().unwrap().thread_id, 101);
}

#[test]
fn a_rejected_token_stops_the_loop_for_good_with_one_log_line() {
    let s = Setup {
        script: vec![("sendMessage", Err(TelegramError::TokenRejected))],
        topics: vec![("A", 5), ("B", 6)],
        ..setup(vec![row(1, "A", 1, "x"), row(2, "B", 2, "y")])
    };
    let r = drive(s);
    assert_eq!(r.logs, ["telegram: token rejected by Telegram, sending stopped"]);
    assert_eq!(r.sends().len(), 1);
    assert!(r.naps.is_empty());
}

#[test]
fn a_set_stop_flag_makes_no_call() {
    let s = Setup { stopped: true, ..setup(vec![row(1, "A", 1, "x")]) };
    assert!(drive(s).methods().is_empty());
}

#[test]
fn a_failed_mark_leads_to_one_resend_after_a_wait() {
    let s = Setup { topics: vec![("A", 5)], mark_failures: 1, ..setup(vec![row(1, "A", 1, "x")]) };
    let r = drive(s);
    assert_eq!(r.sends().len(), 2);
    let t = r.times("sendMessage");
    assert!(t[1] - t[0] >= 1000);
    assert_eq!(r.queued(), 0);
}

#[test]
fn only_an_alert_row_is_not_silent() {
    let alert = OutboxRow { alert: true, ..row(2, "A", 2, "loud") };
    let s = Setup { topics: vec![("A", 5)], ..setup(vec![row(1, "A", 1, "quiet"), alert]) };
    let flags: Vec<bool> = drive(s).sends().into_iter().map(|(_, _, silent)| silent).collect();
    assert_eq!(flags, [true, false]);
}

#[test]
fn topic_rows_create_rename_close_and_reopen() {
    let rows = vec![
        topic_row(1, "A", Phase::Active, "Fix bug"),
        topic_row(2, "A", Phase::Done, "Fix bug"),
        topic_row(3, "A", Phase::Archived, "Fix bug"),
        topic_row(4, "A", Phase::Active, "Fix bug"),
    ];
    let r = drive(setup(rows));
    let want = ["createForumTopic", "editForumTopic", "closeForumTopic", "editForumTopic", "reopenForumTopic"];
    assert_eq!(r.methods(), want);
    let names: Vec<String> = r
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _, _)| m.ends_with("ForumTopic") && m.starts_with(['c', 'e']) && !m.starts_with("close"))
        .map(|(_, b, _)| b["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["Fix bug", "\u{2713} Fix bug", "Fix bug"]);
    let t = r.store.topic("A").unwrap().unwrap();
    assert!(!t.closed);
    assert_eq!(t.title, "Fix bug");
}

#[test]
fn a_close_that_changes_nothing_counts_as_done() {
    let s = Setup {
        script: vec![("closeForumTopic", Ok(env_err(400, "Bad Request: TOPIC_NOT_MODIFIED", None)))],
        topics: vec![("A", 5)],
        ..setup(vec![topic_row(1, "A", Phase::Archived, "T")])
    };
    let r = drive(s);
    assert!(r.store.topic("A").unwrap().unwrap().closed);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_title_with_a_secret_names_the_topic_redacted() {
    let r = drive(setup(vec![topic_row(1, "A", Phase::Active, "fix Bearer abcdef0123456789abcdef")]));
    let body = r.fake.calls.borrow()[0].1.to_string();
    assert!(!body.contains("abcdef0123"));
    assert!(body.contains("redacted"));
}

//! Stage 30: incoming Telegram text (slice T4a), against a fake Bot API on loopback.
//! The token and every text are made-up. A text in General makes a task. A text in a topic goes to its task.
//! The secret text may appear only in the pane and in the SQLite files (the turn and input rows keep it as received).
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

include!("telegram4/shared.rs");

#[test]
fn c01_a_general_text_makes_one_task_one_topic_and_one_paste() {
    rig!(fake, sb, d, {
        let _ = &d;
        wait_for_poll(&fake);
        updates(&fake, &[text_in(701, None, SECRET)]);
        let id = poll("the task", || {
            let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
            r["tasks"].as_array()?.iter().find(|t| t["origin"] == "telegram")?["id"].as_str().map(str::to_owned)
        });
        poll("the topic", || (!of(&fake, "createForumTopic").is_empty()).then_some(()));
        wait_fake(&sb);
        let t = describe(&sb, &id, "ws");
        assert!(sb.pane_input(&t.name).is_empty(), "nothing is pasted before the session starts");
        session_start_hook(&sb, &t);
        assert!(sb.pane_input(&t.name).is_empty(), "nothing is pasted inside the SessionStart hook");
        poll("LIVE", || (field(&sb, &t.id, "runtime") == "LIVE").then_some(()));
        wait_pane(&sb, &t, SECRET);
        wait_text(&fake, 501, ACK);
        let all = sb.rpc("task.list", &json!({"all": true})).unwrap();
        assert_eq!(all["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(of(&fake, "createForumTopic").len(), 1);
        assert_eq!(count(&fake, 501, ACK), 1);
        assert!(sent(&fake).iter().filter(|(t, x, s)| *t == 501 && x == ACK && *s).count() == 1, "silent receipt");
        assert!(log(&sb).contains("telegram: update 701 accepted"));
    });
}

fn wait_for_poll(fake: &FakeBot) {
    poll("the first poll", || (!of(fake, "getUpdates").is_empty()).then_some(()));
}

#[test]
fn c02_a_topic_text_for_a_waiting_task_is_pasted_once_then_the_receipt() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w1", 1);
        updates(&fake, &[text_in(711, Some(501), SECRET)]);
        wait_text(&fake, 501, ACK);
        assert_eq!(pane(&sb, &t), String::from_utf8_lossy(&pasted(SECRET)), "the paste comes before the receipt");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count(&fake, 501, ACK), 1);
        assert_eq!(count(&fake, 501, QUEUED), 0);
    });
}

#[test]
fn c03_a_topic_text_for_a_working_task_is_queued_and_the_receipt_follows_the_drain() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w2", 1);
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "start"}));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
        updates(&fake, &[text_in(721, Some(501), SECRET)]);
        wait_text(&fake, 501, QUEUED);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count(&fake, 501, ACK), 0);
        assert!(pane(&sb, &t).is_empty());
        stop(&sb, &t);
        wait_pane(&sb, &t, SECRET);
        wait_text(&fake, 501, ACK);
        let texts: Vec<String> = sent(&fake).into_iter().map(|(_, x, _)| x).collect();
        let (q, a) = (texts.iter().position(|x| x == QUEUED), texts.iter().position(|x| x == ACK));
        assert!(q < a, "{texts:?}");
    });
}

#[test]
fn c04_a_done_task_gets_the_fixed_line_and_nothing_is_pasted_or_queued() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w3", 1);
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        updates(&fake, &[text_in(731, Some(501), SECRET)]);
        wait_text(&fake, 501, "This task is marked done.");
        std::thread::sleep(Duration::from_millis(500));
        assert!(pane(&sb, &t).is_empty());
        assert_eq!(count(&fake, 501, ACK), 0);
        assert!(view(&sb, &t.id).unwrap().get("pending_inputs").is_none());
    });
}

#[test]
fn c05_a_control_character_gets_the_refusal_line_and_nothing_is_queued() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w4", 1);
        updates(&fake, &[text_in(741, Some(501), "a\u{7}b")]);
        wait_text(&fake, 501, CONTROL);
        std::thread::sleep(Duration::from_millis(500));
        assert!(pane(&sb, &t).is_empty());
        assert_eq!(count(&fake, 501, ACK), 0);
        assert!(view(&sb, &t.id).unwrap().get("pending_inputs").is_none());
    });
}

#[test]
fn c06_a_text_in_a_thread_with_no_task_makes_a_task_that_takes_over_the_thread() {
    rig!(fake, sb, d, {
        let _ = &d;
        wait_for_poll(&fake);
        updates(&fake, &[text_in(751, Some(999), SECRET)]);
        poll("the task", || {
            let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
            r["tasks"].as_array()?.iter().find(|t| t["origin"] == "telegram").map(|_| ())
        });
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count(&fake, 999, NO_TASK), 0);
        assert!(of(&fake, "createForumTopic").is_empty());
        assert_eq!(sb.rpc("task.list", &json!({"all": true})).unwrap()["tasks"].as_array().unwrap().len(), 1);
    });
}

#[test]
fn c07_a_photo_gets_the_unsupported_line() {
    rig!(fake, sb, d, {
        let _ = &d;
        wait_for_poll(&fake);
        let photo = json!({"update_id": 761, "message": {"message_id": 1, "caption": SECRET, "photo": [{"file_id": "x"}],
            "from": {"id": 11, "is_bot": false}, "chat": {"id": 22}}});
        updates(&fake, &[photo]);
        wait_text(&fake, 0, UNSUPPORTED);
        let body: Value = serde_json::from_str(&of(&fake, "sendMessage")[0].body).unwrap();
        assert!(body.get("message_thread_id").is_none(), "a General reply names no thread");
        assert_eq!(sent(&fake).len(), 1);
        assert!(sb.rpc("task.list", &json!({"all": true})).unwrap()["tasks"].as_array().unwrap().is_empty());
    });
}

#[test]
fn c08_a_desktop_send_gets_no_receipt() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w5", 1);
        let r = sb.rpc("task.send", &json!({"task": t.id, "text": SECRET, "source": "desktop"})).unwrap();
        assert_eq!(r["result"], "injected");
        wait_pane(&sb, &t, SECRET);
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(count(&fake, 501, ACK), 0);
    });
}

#[test]
fn c09_the_same_update_is_not_handled_twice_after_a_restart() {
    rig!(fake, sb, d, {
        let t = started(&sb, &fake, "w6", 1);
        updates(&fake, &[text_in(771, Some(501), SECRET)]);
        wait_text(&fake, 501, ACK);
        poll("the next poll", || {
            of(&fake, "getUpdates").iter().any(|c| c.body.contains("\"offset\":772")).then_some(())
        });
        d.stop().unwrap();
        let before = fake.calls().len();
        let _again = common::started(&sb);
        poll("a poll after the restart", || (fake.calls().len() > before).then_some(()));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(pane(&sb, &t), String::from_utf8_lossy(&pasted(SECRET)));
        assert_eq!(count(&fake, 501, ACK), 1);
        assert_eq!(log(&sb).matches("update 771 accepted").count(), 1);
    });
}

#[test]
fn c10_the_text_is_in_no_log_line_and_no_outbox_request() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "w7", 1);
        updates(&fake, &[text_in(781, Some(501), SECRET), text_in(782, Some(999), SECRET)]);
        poll("the new task", || {
            let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
            r["tasks"].as_array()?.iter().find(|t| t["origin"] == "telegram").map(|_| ())
        });
        wait_pane(&sb, &t, SECRET);
        wait_text(&fake, 501, ACK);
        assert!(!log(&sb).contains(SECRET) && !log(&sb).contains(TOKEN));
        assert!(fake.calls().iter().all(|c| !c.body.contains(SECRET)), "a request body holds the text");
        // Allowed: the SQLite files (turn and input rows keep the text as received) and the fake pane record (`claude-input-<name>.log`).
        let found = leaks(sb.root(), SECRET);
        let others: Vec<&PathBuf> = found.iter().filter(|p| !p.to_string_lossy().contains("claude-input-")).collect();
        assert!(others.is_empty(), "{others:?}");
    });
}

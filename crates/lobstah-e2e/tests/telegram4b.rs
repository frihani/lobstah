//! Stage 30, part 2: a foreign user or chat is dropped before anything reads the text.
//! Shares its helpers with `telegram4.rs`. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]
#![expect(dead_code, reason = "the shared helpers serve both files")]

mod common;

include!("telegram4/shared.rs");

fn wait_for_poll(fake: &FakeBot) {
    poll("the first poll", || (!of(fake, "getUpdates").is_empty()).then_some(()));
}

fn text_from(id: i64, user: i64, chat: i64, thread: Option<i64>, text: &str) -> Value {
    let mut u = text_in(id, thread, text); // no-mut: the sender and chat are set below
    u["message"]["from"]["id"] = json!(user);
    u["message"]["chat"]["id"] = json!(chat);
    u
}

#[test]
fn c11_a_text_from_a_foreign_user_or_chat_is_dropped_before_anything_reads_it() {
    rig!(fake, sb, d, {
        let _ = &d;
        let t = started(&sb, &fake, "ws", 1);
        wait_for_poll(&fake);
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "start"}));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
        // The working turn sets the topic icon on its own: let that call land before the baseline.
        poll("the working icon", || {
            fake.calls()
                .iter()
                .any(|c| c.method == "editForumTopic" && c.body.contains("icon_custom_emoji_id"))
                .then_some(())
        });
        let other = "FOREIGN-TEXT-NEVER-READ";
        let tasks =
            |sb: &Sandbox| sb.rpc("task.list", &json!({"all": true})).unwrap()["tasks"].as_array().unwrap().clone();
        let calls = |f: &FakeBot| {
            f.calls()
                .iter()
                .filter(|c| !["getUpdates", "setMyCommands", "sendChatAction"].contains(&c.method.as_str()))
                .count()
        };
        let (n_tasks, n_calls) = (tasks(&sb).len(), calls(&fake));
        updates(
            &fake,
            &[
                text_from(801, 99, 22, None, other),
                text_from(802, 99, 22, Some(501), other),
                text_from(803, 11, 33, None, other),
                text_from(804, 11, 33, Some(501), other),
            ],
        );
        poll("four drops", || (log(&sb).matches("dropped").count() >= 4).then_some(()));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(tasks(&sb).len(), n_tasks);
        assert!(view(&sb, &t.id).unwrap().get("pending_inputs").is_none(), "a WORKING task queued no input");
        assert!(sb.pane_input(&t.name).is_empty(), "nothing pasted");
        assert_eq!(calls(&fake), n_calls, "no call but getUpdates");
        let text = log(&sb);
        assert!(!text.contains(other));
        for id in 801..=804 {
            assert!(text.contains(&format!("telegram: update {id} dropped")), "{id}");
        }
        assert!(!text.contains(&format!("update {} accepted", 801)));
    });
}

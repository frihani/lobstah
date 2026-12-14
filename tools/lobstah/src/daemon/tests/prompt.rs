//! The `initial_prompt` of `task.create`.

use super::*;

/// The number of queued inputs of a task.
pub(super) fn pending(s: &State, task_id: &str) -> usize {
    let task = s.tasks.get_task(task_id).unwrap();
    s.tasks.pending_inputs(&task).unwrap()
}

fn create(s: &State, extra: &Value) -> (Response, Option<String>) {
    let mut params = json!({"origin": "desktop", "cwd": "/w/p"}); // no-mut: extra keys are added
    params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let r = ask(s, "task.create", &params);
    let id = r.result.as_ref().and_then(|v| v["task_id"].as_str()).map(str::to_owned);
    (r, id)
}

#[test]
fn a_prompt_is_queued_once_for_the_new_task() {
    let s = state_with(&[]);
    let (r, id) = create(&s, &json!({"initial_prompt": "plan the work"}));
    assert!(r.error.is_none(), "{r:?}");
    assert_eq!(pending(&s, &id.unwrap()), 1);
}

#[test]
fn no_prompt_and_a_blank_prompt_queue_nothing() {
    let s = state_with(&[]);
    for extra in
        [json!({}), json!({"initial_prompt": ""}), json!({"initial_prompt": " \n\t "}), json!({"initial_prompt": null})]
    {
        let (r, id) = create(&s, &extra);
        assert!(r.error.is_none(), "{r:?}");
        assert_eq!(pending(&s, &id.unwrap()), 0);
    }
}

#[test]
fn a_prompt_over_the_limit_or_with_a_control_character_fails_and_creates_no_task() {
    let s = state_with(&[]);
    for text in ["x".repeat(lobstah_tasks::TURN_TEXT_MAX + 1), "a\u{7}b".to_owned()] {
        let (r, id) = create(&s, &json!({"initial_prompt": text}));
        assert_eq!(code(&r), Some(ErrorCode::InvalidRequest), "{r:?}");
        assert!(id.is_none());
        assert!(!r.error.as_ref().unwrap().message.contains("xxx"));
    }
    let listed = ask(&s, "task.list", &json!({})).result.unwrap();
    assert!(listed["tasks"].as_array().unwrap().is_empty());
}

//! The `AskUserQuestion` answer of the `PreToolUse` hook (SPEC 26).
//!
//! Contract with Claude Code, from the Go original `internal/interaction/interaction.go` (`UpdatedInput`,
//! lines 119 to 131, and `AnswerQuestion`, lines 216 to 222): the hook prints
//! `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{...}}}`.
//! `updatedInput` is the original tool input, unchanged, plus `answers`: an object from the question text to the
//! chosen option label (`QuestionAnswers`, lines 90 to 93). Claude allows 1 to 4 questions with 2 to 4 options
//! (line 52). This slice takes one question, single choice, with 2 to 4 options and no empty label.
//! Anything else, and every failure, prints nothing, so Claude draws its own prompt.

use std::path::Path;
use std::time::Duration;

use lobstah_claude::hooks::{self, HookEnv};
use lobstah_core::telegram::question::{OPTIONS_MAX, OPTIONS_MIN};
use serde_json::{Map, Value, json};

use super::{CALL, text_of, wait_outcome};

/// The tool whose question this hook may answer.
const TOOL: &str = "AskUserQuestion";

/// The one supported question: its text and its `(label, description)` options, as received.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub question: String,
    pub options: Vec<(String, String)>,
}

/// The question of a `PreToolUse` event, or `None` for any other shape.
pub(crate) fn shape_of(event: &Value) -> Option<Ask> {
    let questions = event.get("tool_input")?.get("questions")?.as_array()?;
    let [one] = questions.as_slice() else { return None };
    match one.get("multiSelect") {
        None | Some(Value::Bool(false)) => {}
        _ => return None,
    }
    let question = one.get("question")?.as_str()?.to_owned();
    let raw = one.get("options")?.as_array()?;
    if !(OPTIONS_MIN..=OPTIONS_MAX).contains(&raw.len()) {
        return None;
    }
    let mut options = Vec::new(); // no-mut: options are pushed
    for item in raw {
        let label = item.get("label")?.as_str()?;
        if label.trim().is_empty() {
            return None;
        }
        let description = item.get("description").and_then(Value::as_str).unwrap_or_default();
        options.push((label.to_owned(), description.to_owned()));
    }
    Some(Ask { question, options })
}

/// The decision that answers the question with `label`. The original tool input is kept and `answers` is added.
pub(crate) fn answer_json(tool_input: &Value, question: &str, label: &str) -> Option<Value> {
    let mut input: Map<String, Value> = tool_input.as_object()?.clone(); // no-mut: answers is inserted
    input.insert("answers".to_owned(), json!({ question: label }));
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": input,
    }}))
}

/// Asks for a card and waits. `Some` only for a tap on this hook's own card. The label comes from the options of
/// this process, by the index the daemon returns, and a wrong index gives `None`.
pub(crate) fn answer(socket: &Path, env: &HookEnv, event: &Value, pause: Duration) -> Option<Value> {
    if text_of(event, "hook_event_name") != "PreToolUse" || text_of(event, "tool_name") != TOOL {
        return None;
    }
    let ask = shape_of(event)?;
    let options: Vec<Value> = ask.options.iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
    let params = json!({
        "task_id": env.task_id,
        "runtime_id": env.runtime_id,
        "session_id": text_of(event, "session_id"),
        "tool_name": TOOL,
        "kind": "question",
        "question": ask.question,
        "options": options,
    });
    let opened = hooks::call_value(socket.to_path_buf(), "interaction.open", params, CALL).ok()?;
    let outcome = wait_outcome(socket, &opened, pause)?;
    if outcome.get("state").and_then(Value::as_str) != Some("choice") {
        return None;
    }
    let index = usize::try_from(outcome.get("index").and_then(Value::as_u64)?).ok()?;
    let (label, _) = ask.options.get(index)?;
    answer_json(event.get("tool_input")?, &ask.question, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(questions: &Value) -> Value {
        json!({"hook_event_name": "PreToolUse", "tool_name": TOOL, "tool_input": {"questions": questions}})
    }

    fn one(options: usize, multi: Option<bool>) -> Value {
        let list: Vec<Value> =
            (1..=options).map(|n| json!({"label": format!("L{n}"), "description": format!("D{n}")})).collect();
        let mut q = json!({"question": "Which?", "header": "H", "options": list}); // no-mut: multiSelect is added
        if let Some(m) = multi {
            q["multiSelect"] = json!(m);
        }
        q
    }

    #[test]
    fn one_single_choice_question_with_two_to_four_options_passes() {
        for n in [2, 3, 4] {
            for multi in [None, Some(false)] {
                let ask = shape_of(&event(&json!([one(n, multi)]))).unwrap();
                assert_eq!((ask.question.as_str(), ask.options.len()), ("Which?", n));
            }
        }
        assert_eq!(shape_of(&event(&json!([one(2, None)]))).unwrap().options[1], ("L2".to_owned(), "D2".to_owned()));
    }

    #[test]
    fn every_other_shape_is_unsupported() {
        assert!(shape_of(&event(&json!([one(2, None), one(2, None)]))).is_none());
        assert!(shape_of(&event(&json!([]))).is_none());
        assert!(shape_of(&event(&json!([one(3, Some(true))]))).is_none());
        assert!(shape_of(&event(&json!([one(1, None)]))).is_none());
        assert!(shape_of(&event(&json!([one(5, None)]))).is_none());
        let mut empty = one(2, None); // no-mut: a label is blanked
        empty["options"][1]["label"] = json!("  ");
        assert!(shape_of(&event(&json!([empty]))).is_none());
        assert!(shape_of(&json!({"tool_input": {}})).is_none());
        let mut odd = one(2, None); // no-mut: multiSelect is set to a string
        odd["multiSelect"] = json!("no");
        assert!(shape_of(&event(&json!([odd]))).is_none());
    }

    #[test]
    fn the_answer_json_matches_the_contract_exactly() {
        let input = json!({"questions": [one(2, None)]});
        let got = answer_json(&input, "Which?", "L2").unwrap().to_string();
        let want = concat!(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":"#,
            r#"{"answers":{"Which?":"L2"},"questions":[{"header":"H","options":[{"description":"D1","label":"L1"},"#,
            r#"{"description":"D2","label":"L2"}],"question":"Which?"}]}}}"#
        );
        assert_eq!(got, want);
        assert!(answer_json(&json!("text"), "q", "l").is_none());
        assert!(!got.contains("deny"));
    }
}

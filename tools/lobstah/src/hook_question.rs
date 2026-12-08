//! The `AskUserQuestion` answer of the `PreToolUse` hook (SPEC 26).
//!
//! Contract with Claude Code, from the Go original `internal/interaction/interaction.go` (`UpdatedInput`,
//! lines 119 to 131, and `AnswerQuestion`, lines 216 to 222): the hook prints
//! `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{...}}}`.
//! `updatedInput` is the original tool input, unchanged, plus `answers`: an object from the question text to the
//! chosen option label (`QuestionAnswers`, lines 90 to 93). Claude allows 1 to 4 questions with 2 to 4 options
//! (line 52). One question, or two to four asked one after the other, all single choice with fitting options.
//! Anything else, and every failure, prints nothing, so Claude draws its own prompt.

use std::path::Path;
use std::time::Duration;

use lobstah_claude::hooks::{self, HookEnv};
use lobstah_core::telegram::questions::{Facts, Shape, place_text, shape};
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

/// One question as received, and whether it is multi-select. `None` for a malformed entry.
fn raw_of(one: &Value) -> Option<(bool, Ask)> {
    let multi = !matches!(one.get("multiSelect"), None | Some(Value::Bool(false)));
    let question = one.get("question")?.as_str()?.to_owned();
    let mut options = Vec::new(); // no-mut: options are pushed
    for item in one.get("options")?.as_array()? {
        let label = item.get("label")?.as_str()?;
        let description = item.get("description").and_then(Value::as_str).unwrap_or_default();
        options.push((label.to_owned(), description.to_owned()));
    }
    Some((multi, Ask { question, options }))
}

/// The questions of a `PreToolUse` event that get cards, in order: one, or two to four asked in sequence.
/// `None` for any other shape: a multi-select question, options that do not fit, no question or more than four.
pub(crate) fn asks_of(event: &Value) -> Option<Vec<Ask>> {
    let list = event.get("tool_input")?.get("questions")?.as_array()?;
    let raws = list.iter().map(raw_of).collect::<Option<Vec<_>>>()?;
    let facts: Vec<Facts<'_>> =
        raws.iter().map(|(multi, ask)| Facts { multi: *multi, options: &ask.options }).collect();
    if shape(&facts) == Shape::None {
        return None;
    }
    Some(raws.into_iter().map(|(_, ask)| ask).collect())
}

/// The decision that answers the questions. The original tool input is kept and `answers` is added, keyed by the
/// question text. Two questions with the same text give `None`, so an answer is never lost.
pub(crate) fn answers_json(tool_input: &Value, chosen: &[(String, String)]) -> Option<Value> {
    let mut input: Map<String, Value> = tool_input.as_object()?.clone(); // no-mut: answers is inserted
    let answers: Map<String, Value> = chosen.iter().map(|(q, l)| (q.clone(), json!(l))).collect();
    if answers.len() != chosen.len() {
        return None;
    }
    input.insert("answers".to_owned(), Value::Object(answers));
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "allow",
        "updatedInput": input,
    }}))
}

/// Asks one card and waits. The label is the one of the option at the index the daemon returns.
fn ask_one(
    socket: &Path,
    env: &HookEnv,
    event: &Value,
    at: (usize, usize),
    ask: &Ask,
    pause: Duration,
) -> Option<String> {
    let options: Vec<Value> = ask.options.iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
    let params = json!({
        "task_id": env.task_id,
        "runtime_id": env.runtime_id,
        "session_id": text_of(event, "session_id"),
        "tool_name": TOOL,
        "kind": "question",
        "question": place_text(at.0, at.1, &ask.question),
        "options": options,
    });
    let opened = hooks::call_value(socket.to_path_buf(), "interaction.open", params, CALL).ok()?;
    let outcome = wait_outcome(socket, &opened, pause)?;
    if outcome.get("state").and_then(Value::as_str) != Some("choice") {
        return None;
    }
    let index = usize::try_from(outcome.get("index").and_then(Value::as_u64)?).ok()?;
    ask.options.get(index).map(|(label, _)| label.clone())
}

/// Asks the cards in order and waits for each. `Some` only when every card got a tap on its own card. Any card
/// that ends without a tap stops the loop, opens no further card and gives `None`: Claude asks in the terminal.
pub(crate) fn answer(socket: &Path, env: &HookEnv, event: &Value, pause: Duration) -> Option<Value> {
    if text_of(event, "hook_event_name") != "PreToolUse" || text_of(event, "tool_name") != TOOL {
        return None;
    }
    let asks = asks_of(event)?;
    let mut chosen = Vec::new(); // no-mut: one answer is pushed per card
    for (n, ask) in asks.iter().enumerate() {
        let label = ask_one(socket, env, event, (n.saturating_add(1), asks.len()), ask, pause)?;
        chosen.push((ask.question.clone(), label));
    }
    answers_json(event.get("tool_input")?, &chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single(event: &Value) -> Option<Ask> {
        asks_of(event).filter(|v| v.len() == 1).and_then(|v| v.into_iter().next())
    }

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
                let ask = single(&event(&json!([one(n, multi)]))).unwrap();
                assert_eq!((ask.question.as_str(), ask.options.len()), ("Which?", n));
            }
        }
        assert_eq!(single(&event(&json!([one(2, None)]))).unwrap().options[1], ("L2".to_owned(), "D2".to_owned()));
    }

    #[test]
    fn every_other_shape_is_unsupported() {
        assert!(single(&event(&json!([one(2, None), one(2, None)]))).is_none());
        assert!(asks_of(&event(&json!([one(2, None), one(2, Some(true))]))).is_none());
        assert!(asks_of(&event(&json!([one(2, None), one(5, None)]))).is_none());
        assert!(asks_of(&event(&json!(vec![one(2, None); 5]))).is_none());
        assert_eq!(asks_of(&event(&json!(vec![one(2, None); 4]))).unwrap().len(), 4);
        assert!(single(&event(&json!([]))).is_none());
        assert!(single(&event(&json!([one(3, Some(true))]))).is_none());
        assert!(single(&event(&json!([one(1, None)]))).is_none());
        assert!(single(&event(&json!([one(5, None)]))).is_none());
        let mut empty = one(2, None); // no-mut: a label is blanked
        empty["options"][1]["label"] = json!("  ");
        assert!(single(&event(&json!([empty]))).is_none());
        assert!(single(&json!({"tool_input": {}})).is_none());
        let mut odd = one(2, None); // no-mut: multiSelect is set to a string
        odd["multiSelect"] = json!("no");
        assert!(single(&event(&json!([odd]))).is_none());
    }

    #[test]
    fn the_answer_json_matches_the_contract_exactly() {
        let input = json!({"questions": [one(2, None)]});
        let got = answers_json(&input, &[("Which?".to_owned(), "L2".to_owned())]).unwrap().to_string();
        let want = concat!(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":"#,
            r#"{"answers":{"Which?":"L2"},"questions":[{"header":"H","options":[{"description":"D1","label":"L1"},"#,
            r#"{"description":"D2","label":"L2"}],"question":"Which?"}]}}}"#
        );
        assert_eq!(got, want);
        assert!(answers_json(&json!("text"), &[("q".to_owned(), "l".to_owned())]).is_none());
        assert!(!got.contains("deny"));
    }

    fn pair(q: &str, a: &str) -> (String, String) {
        (q.to_owned(), a.to_owned())
    }

    #[test]
    fn two_answers_print_in_the_exact_form() {
        let input = json!({"questions": []});
        let got = answers_json(&input, &[pair("A?", "x"), pair("B?", "y")]).unwrap().to_string();
        let want = concat!(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":"#,
            r#"{"answers":{"A?":"x","B?":"y"},"questions":[]}}}"#
        );
        assert_eq!(got, want);
    }

    #[test]
    fn four_answers_escape_a_quote_and_a_backslash_and_a_repeat_gives_none() {
        let input = json!({"q": 1});
        let four = [pair("say \"hi\"?", "a\\b"), pair("Q2", "2"), pair("Q3", "3"), pair("Q4", "4")];
        let got = answers_json(&input, &four).unwrap().to_string();
        let want = concat!(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":"#,
            r#"{"answers":{"Q2":"2","Q3":"3","Q4":"4","say \"hi\"?":"a\\b"},"q":1}}}"#
        );
        assert_eq!(got, want);
        assert!(answers_json(&input, &[pair("Q", "1"), pair("Q", "2")]).is_none());
    }
}

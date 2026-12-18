use super::*;
use crate::output::sink::Sink;
use lobstah_rpc as rpc;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

fn ts(text: &str) -> i64 {
    recur::parse_due(text).unwrap()
}

// 2026-12-06 is a Sunday.
fn now() -> i64 {
    ts("2026-12-06 10:00")
}

fn made(args: &[&str]) -> Plan {
    plan_remind(&words(args), now()).unwrap()
}

fn fail(args: &[&str]) -> String {
    plan_remind(&words(args), now()).unwrap_err().to_string()
}

fn create(selector: &str, prompt: &str, due: &str, rule: &str, keep_open: bool) -> Plan {
    Plan::Create { selector: selector.into(), prompt: prompt.into(), due_secs: ts(due), recur: rule.into(), keep_open }
}

#[test]
fn the_first_word_is_the_task_and_the_rest_join_into_the_prompt() {
    assert_eq!(
        made(&["t1", "--at", "2026-12-07", "check", "the", "build"]),
        create("t1", "check the build", "2026-12-07", "", false)
    );
    assert_eq!(made(&["--at=2026-12-07 09:30", "t1", "go"]), create("t1", "go", "2026-12-07 09:30", "", false));
    assert_eq!(
        made(&["t1", "go", "--keep-open", "--at", "2026-12-07T09:30"]),
        create("t1", "go", "2026-12-07 09:30", "", true)
    );
}

#[test]
fn every_alone_sets_the_next_occurrence_after_now() {
    assert_eq!(
        made(&["t1", "--every", "daily:09:00", "x"]),
        create("t1", "x", "2026-12-07 09:00", "daily:09:00", false)
    );
    assert_eq!(made(&["t1", "--every=hourly:9-17", "x"]), create("t1", "x", "2026-12-06 11:00", "hourly:9-17", false));
}

#[test]
fn at_wins_the_first_time_and_every_keeps_the_rule() {
    assert_eq!(
        made(&["t1", "--every", "daily:09:00", "--at", "2026-12-25", "x"]),
        create("t1", "x", "2026-12-25", "daily:09:00", false)
    );
}

#[test]
fn a_time_in_the_past_is_accepted() {
    assert_eq!(made(&["t1", "--at", "2001-01-01", "x"]), create("t1", "x", "2001-01-01", "", false));
}

#[test]
fn a_missing_task_prompt_or_time_is_a_usage_error() {
    for args in [
        &["--at", "2026-12-07", "x"][..],
        &["t1", "--at", "2026-12-07"],
        &["t1", "--at", "2026-12-07", "  "],
        &["t1", "x"],
        &[],
    ] {
        assert_eq!(fail(args), REMIND_USAGE, "{args:?}");
    }
}

#[test]
fn bad_input_gives_the_spec_message_unchanged() {
    assert_eq!(
        fail(&["t1", "--every", "yearly:1", "x"]),
        "recur \"yearly:1\": unknown kind \"yearly\" (want daily, weekly, monthly, or hourly)"
    );
    assert_eq!(fail(&["t1", "--every", "daily:25:00", "x"]), "recur \"daily:25:00\": \"25\" is not an hour 0-23");
    assert!(fail(&["t1", "--at", "soon", "x"]).starts_with("--at \"soon\" is not a date"));
    assert_eq!(fail(&["t1", "--bogus", "x"]), "remind: unknown flag --bogus");
    assert_eq!(fail(&["t1", "--at"]), "remind: --at needs a value");
    assert_eq!(fail(&["t1", "--every"]), "remind: --every needs a value");
}

#[test]
fn help_wins_in_either_form() {
    assert_eq!(made(&["--help"]), Plan::Help);
    assert_eq!(made(&["t1", "-h"]), Plan::Help);
}

type Calls = std::cell::RefCell<Vec<(String, Value)>>;

fn run_with(
    reply: Result<Value, rpc::CallError>,
    f: impl FnOnce(Call<'_>, &mut &Sink) -> Result<(), Failure>,
) -> (Result<(), String>, String, Vec<(String, Value)>) {
    let (out, calls) = (Sink::default(), Calls::default());
    let reply = std::cell::RefCell::new(Some(reply));
    let call = |m: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push((m.to_owned(), p.clone()));
        reply.borrow_mut().take().unwrap_or(Ok(json!({}))).map_err(Into::into)
    };
    let got = f(&call, &mut &out).map_err(|e| e.to_string());
    (got, out.text(), calls.take())
}

fn view(extra: &Value) -> Value {
    let mut base = json!({ // no-mut: fields are merged below
        "id": "ab12cd34-0000-4000-8000-000000000001", "short_id": "ab12cd", "task_id": "t",
        "prompt": "check the build", "created_at": "2026-12-06T10:00:00Z", "due_at": "2026-12-07T09:00:00Z",
    });
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

#[test]
fn create_prints_four_lines_and_sends_the_rpc_fields() {
    let reply = view(&json!({"recur": "daily:09:00"}));
    let (got, out, calls) = run_with(Ok(reply), |call, out| {
        remind(call, &words(&["t1", "--every", "daily:09:00", "--keep-open", "check", "the build"]), now(), out)
    });
    assert_eq!(got, Ok(()));
    assert_eq!(
        out,
        "ab12cd  due 2026-12-07 09:00\n  check the build\n  recurs: daily:09:00\n  cancel with: lobstah unremind ab12cd\n"
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "reminder.create");
    assert_eq!(
        calls[0].1,
        json!({"selector": "t1", "prompt": "check the build", "due_at": "2026-12-07T09:00:00Z", "recur": "daily:09:00", "keep_open": true})
    );
}

#[test]
fn a_one_shot_prints_no_recurs_line_and_help_calls_nothing() {
    let (_, out, _) = run_with(Ok(view(&json!({}))), |call, out| {
        remind(call, &words(&["t1", "--at", "2026-12-07", "x"]), now(), out)
    });
    assert_eq!(out.lines().count(), 3);
    let (got, out, calls) = run_with(Ok(json!({})), |call, out| remind(call, &words(&["--help"]), now(), out));
    assert_eq!((got, out.starts_with("usage: lobstah remind"), calls.len()), (Ok(()), true, 0));
}

#[test]
fn stored_and_echoed_control_characters_never_reach_the_output_or_the_error() {
    let reply = view(&json!({"prompt": "a\u{1b}[31mred\u{7}\u{202e}x", "recur": "daily:\u{1b}09:00"}));
    let (_, out, _) =
        run_with(Ok(reply), |call, out| remind(call, &words(&["t1", "--at", "2026-12-07", "x"]), now(), out));
    assert!(!out.contains('\u{1b}') && !out.contains('\u{7}') && !out.contains('\u{202e}'), "{out:?}");
    let wire = rpc::CallError::Remote(rpc::WireError {
        code: rpc::ErrorCode::InvalidRequest,
        message: "bad \u{1b}[2J text".into(),
    });
    let (got, _, _) =
        run_with(Err(wire), |call, out| remind(call, &words(&["t1", "--at", "2026-12-07", "x"]), now(), out));
    let err = got.unwrap_err();
    assert!(!err.contains('\u{1b}') && err.contains("bad"), "{err:?}");
    assert!(!fail(&["t1", "--bogus\u{1b}", "x"]).is_empty());
    let shown = safe_error(plan_remind(&words(&["t1", "--bogus\u{1b}[2J", "x"]), now()).unwrap_err()).to_string();
    assert!(!shown.contains('\u{1b}'), "{shown:?}");
}

#[test]
fn reminders_flags() {
    assert_eq!(plan_list(&words(&[])).unwrap(), ListPlan::List { all: false, json: false });
    assert_eq!(plan_list(&words(&["--all", "--json"])).unwrap(), ListPlan::List { all: true, json: true });
    assert_eq!(plan_list(&words(&["-h"])).unwrap(), ListPlan::Help);
    assert_eq!(plan_list(&words(&["--all", "--help"])).unwrap(), ListPlan::Help);
    assert_eq!(plan_list(&words(&["--wide"])).unwrap_err().to_string(), "reminders: unknown argument --wide");
    assert_eq!(plan_list(&words(&["x"])).unwrap_err().to_string(), "reminders: unknown argument x");
}

#[test]
fn an_empty_list_prints_the_three_hint_lines_or_an_empty_json_array() {
    let (_, out, calls) = run_with(Ok(json!({})), |call, out| list(call, &[], out));
    assert_eq!(
        out,
        "no reminders recorded yet\n  record one with: lobstah remind <task> --at <time> \"<prompt>\"\n  or recurring:    lobstah remind <task> --every <rule> \"<prompt>\"\n"
    );
    assert_eq!(calls[0], ("reminder.list".to_owned(), json!({"all": false})));
    let (_, out, calls) = run_with(Ok(json!({})), |call, out| list(call, &words(&["--json", "--all"]), out));
    assert_eq!((out.as_str(), &calls[0].1), ("[]\n", &json!({"all": true})));
}

#[test]
fn the_table_has_aligned_columns_states_and_a_cut_prompt() {
    let long = "word ".repeat(30);
    let rows = json!({"reminders": [
        view(&json!({"task_short_id": "aaaaaa", "recur": "weekly:mon:09:00"})),
        view(&json!({"short_id": "ff0000", "task_short_id": "bbbbbb", "fired_at": "2026-12-07T09:00:05Z", "fired_via": "queue", "prompt": "line one\n\tline  two"})),
        view(&json!({"short_id": "ee0000", "task_short_id": "cccccc", "cancelled": true, "prompt": long})),
    ]});
    let (_, out, _) = run_with(Ok(rows), |call, out| list(call, &words(&["--all"]), out));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "ID      STATE        DUE               RECUR             TASK    PROMPT");
    assert_eq!(lines[1], "ab12cd  pending      2026-12-07 09:00  weekly:mon:09:00  aaaaaa  check the build");
    assert_eq!(lines[2], "ff0000  fired:queue  2026-12-07 09:00  -                 bbbbbb  line one line two");
    assert!(lines[3].starts_with("ee0000  cancelled  "), "{}", lines[3]);
    let prompt = lines[3].rsplit("  ").next().unwrap();
    assert_eq!(prompt.chars().count(), 70);
    assert!(prompt.ends_with('\u{2026}'));
}

#[test]
fn json_output_is_the_indented_array_of_views() {
    let rows = json!({"reminders": [view(&json!({}))]});
    let (_, out, _) = run_with(Ok(rows), |call, out| list(call, &words(&["--json"]), out));
    assert!(out.starts_with("[\n  {\n    \"created_at\""), "{out}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()[0]["short_id"], "ab12cd");
}

#[test]
fn a_table_never_shows_a_control_character() {
    let rows = json!({"reminders": [view(&json!({"prompt": "x\u{1b}[2Jy", "recur": "a\u{7}b"}))]});
    let (_, out, _) = run_with(Ok(rows), |call, out| list(call, &[], out));
    assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
}

#[test]
fn unremind_plans() {
    assert_eq!(plan_unremind(&words(&["ab12cd"])).unwrap(), CancelPlan::Cancel("ab12cd".into()));
    assert_eq!(plan_unremind(&words(&["--help"])).unwrap(), CancelPlan::Help);
    assert_eq!(plan_unremind(&words(&["-h"])).unwrap(), CancelPlan::Help);
    assert_eq!(plan_unremind(&[]).unwrap_err().to_string(), UNREMIND_USAGE);
    assert_eq!(plan_unremind(&words(&["--now", "a"])).unwrap_err().to_string(), "unremind: unknown flag --now");
    assert_eq!(plan_unremind(&words(&["a", "b"])).unwrap_err().to_string(), "unremind: unexpected argument b");
}

#[test]
fn unremind_prints_the_id_as_typed() {
    let (got, out, calls) = run_with(Ok(json!({})), |call, out| unremind(call, &words(&["ab12cd"]), out));
    assert_eq!((got, out.as_str()), (Ok(()), "cancelled ab12cd; it will not fire\n"));
    assert_eq!(calls[0], ("reminder.cancel".to_owned(), json!({"id": "ab12cd"})));
    let (_, out, _) = run_with(Ok(json!({})), |call, out| unremind(call, &words(&["--help"]), out));
    assert!(out.starts_with("usage: lobstah unremind <id>"));
}

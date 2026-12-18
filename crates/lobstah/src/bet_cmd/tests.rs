use super::*;
use crate::output::sink::Sink;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

fn utc(_: i64) -> i64 {
    0
}

fn plan_bet_utc(w: &[String]) -> Result<Plan, Failure> {
    plan_bet(w, &utc)
}

fn params(plan: Result<Plan, Failure>) -> Value {
    match plan.unwrap() {
        Plan::Call(v) => v,
        Plan::Help(t) => panic!("help: {t}"),
    }
}

fn fail(plan: Result<Plan, Failure>) -> String {
    plan.unwrap_err().to_string()
}

#[test]
fn bet_reads_percent_or_fraction_and_joins_the_claim() {
    let a = params(plan_bet_utc(&words(&["-d", "risk", "-c", "70", "it", "breaks"])));
    let b = params(plan_bet_utc(&words(&["it", "breaks", "--domain=risk", "--confidence=0.7"])));
    assert_eq!(a, b);
    assert_eq!(a["claim"], "it breaks");
    assert!((a["confidence"].as_f64().unwrap() - 0.7).abs() < 1e-9);
}

#[test]
fn bet_date_and_rule_and_task_go_to_the_daemon() {
    let p = params(plan_bet_utc(&words(&[
        "-d",
        "effort",
        "-c",
        "60",
        "--by",
        "2026-12-01",
        "--criterion",
        "ask Sam",
        "--task",
        "t1",
        "x",
    ])));
    assert_eq!(
        (p["due_at"].as_str(), p["resolves"].as_str(), p["selector"].as_str()),
        (Some("2026-12-01T00:00:00Z"), Some("ask Sam"), Some("t1"))
    );
}

#[test]
fn bet_errors_use_the_spec_texts() {
    let run = |a: &[&str]| fail(plan_bet_utc(&words(a)));
    assert_eq!(run(&["--nope"]), "bet: unknown flag --nope");
    assert_eq!(run(&["x", "-d"]), "bet: -d needs a value");
    assert_eq!(run(&["-c", "lots"]), "bet: confidence \"lots\" is not a number");
    assert_eq!(run(&["--by", "soon"]), "bet: --by \"soon\" is not a date like 2026-12-01");
    assert_eq!(
        run(&["-d", "luck", "-c", "50", "x"]),
        "bet: unknown domain \"luck\", want one of architecture, effort, risk"
    );
    let range = "bet: confidence must sit between 0 and 100 exclusive; certainty is not a prediction";
    assert_eq!(run(&["-d", "risk", "-c", "100", "x"]), range);
    assert_eq!(run(&["-d", "risk", "-c", "-5", "x"]), range);
    assert!(run(&["-d", "risk", "-c", "0", "x"]).starts_with("bet: record a judgment"));
    assert!(run(&["-d", "risk", "-c", "50"]).starts_with("bet: record a judgment"));
}

#[test]
fn update_needs_an_id_a_number_and_a_reason() {
    let p = params(plan_update(&words(&["abc", "-c", "80", "saw", "it"])));
    assert_eq!((p["id"].as_str(), p["reason"].as_str()), (Some("abc"), Some("saw it")));
    assert!(fail(plan_update(&words(&["abc", "-c", "80"]))).starts_with("update: revise"));
    assert_eq!(fail(plan_update(&words(&["abc", "--x"]))), "update: unknown flag --x");
    assert_eq!(fail(plan_update(&words(&["-c", "z"]))), "update: confidence \"z\" is not a number");
}

#[test]
fn update_refuses_a_confidence_out_of_range_before_the_call() {
    let range = "update: confidence must sit between 0 and 100 exclusive; certainty is not a prediction";
    for bad in ["nan", "inf", "-inf", "100", "-5"] {
        assert_eq!(fail(plan_update(&words(&["abc", "-c", bad, "why"]))), range, "{bad}");
    }
}

fn east(hours: i64) -> impl Fn(i64) -> i64 {
    move |_| hours * 3_600
}

fn due_in(off: &dyn Fn(i64) -> i64, by: &str) -> String {
    let p = params(plan_bet(&words(&["-d", "risk", "-c", "70", "--by", by, "x"]), off));
    p["due_at"].as_str().unwrap().to_owned()
}

#[test]
fn by_is_the_local_midnight_stored_in_utc() {
    assert_eq!(due_in(&east(-5), "2026-12-20"), "2026-12-20T05:00:00Z");
    assert_eq!(due_in(&east(1), "2026-12-20"), "2026-12-19T23:00:00Z");
}

#[test]
fn by_uses_the_offset_of_the_due_day_across_a_zone_change() {
    // zone moves from UTC+1 to UTC+2 at 2026-03-29T01:00:00Z; local midnight of the 29th is still +1
    let europe = |t: i64| if t >= 1_774_746_000 { 7_200 } else { 3_600 };
    assert_eq!(due_in(&europe, "2026-03-29"), "2026-03-28T23:00:00Z");
    assert_eq!(due_in(&europe, "2026-03-30"), "2026-03-29T22:00:00Z");
}

#[test]
fn shown_dates_are_the_local_day() {
    let bet = json!({"id": "i1", "due_at": "2026-12-19T23:00:00Z", "resolves": "r", "domain": "risk",
        "confidence": 0.7, "claim": "c",
        "forecasts": [{"confidence": 0.6, "stated_at": "2026-12-19T23:00:00Z", "reason": ""},
                      {"confidence": 0.7, "stated_at": "2026-12-20T04:59:00Z", "reason": ""}]});
    assert!(opened_lines(&bet, &east(1)).contains(&"  check back after 2026-12-20".to_owned()));
    assert!(opened_lines(&bet, &east(0)).contains(&"  check back after 2026-12-19".to_owned()));
    assert!(updated_lines(&bet, &east(1)).contains(&"    2026-12-20   60%".to_owned()));
    let west = updated_lines(&bet, &east(-5));
    assert!(west.contains(&"    2026-12-19   60%".to_owned()) && west.contains(&"    2026-12-19   70%".to_owned()));
    let listed = list_lines(&json!({"bets": [bet]}), &east(1)).join("\n");
    assert!(listed.contains("i1  due 2026-12-20"), "{listed}");
}

#[test]
fn settle_needs_a_verdict_and_keeps_the_note() {
    let p = params(plan_settle(&words(&["abc", "--missed", "too", "slow"])));
    assert_eq!((p["held"].as_bool(), p["note"].as_str()), (Some(false), Some("too slow")));
    assert_eq!(params(plan_settle(&words(&["--true", "abc"])))["held"], true);
    assert!(fail(plan_settle(&words(&["abc"]))).starts_with("settle: record how"));
    assert_eq!(fail(plan_settle(&words(&["abc", "--maybe"]))), "settle: unknown flag --maybe");
}

#[test]
fn withdraw_and_bets_parse() {
    let p = params(plan_withdraw(&words(&["abc", "a", "typo"])));
    assert_eq!((p["id"].as_str(), p["reason"].as_str()), (Some("abc"), Some("a typo")));
    assert!(fail(plan_withdraw(&words(&[]))).ends_with("Being wrong is the data."));
    assert_eq!(fail(plan_withdraw(&words(&["--x"]))), "withdraw: unknown flag --x");
    assert_eq!(params(plan_bets(&words(&["--all"])))["all"], true);
    assert_eq!(params(plan_bets(&words(&[])))["all"], false);
    assert_eq!(fail(plan_bets(&words(&["x"]))), "bets: unknown argument x");
}

fn text_of(out: &Sink) -> String {
    out.text()
}

fn bet_view() -> Value {
    json!({"id": "i1", "domain": "risk", "confidence": 0.7, "claim": "it breaks", "opened_at": "2026-09-01T00:00:00Z",
        "forecasts": [{"confidence": 0.6, "stated_at": "2026-09-01T00:00:00Z", "reason": ""},
                      {"confidence": 0.7, "stated_at": "2026-09-02T00:00:00Z", "reason": "saw it"}]})
}

#[test]
fn bet_prints_the_rule_hint_when_there_is_none() {
    let out = Sink::default();
    let call = |m: &str, _: &Value| -> Result<Value, Failure> {
        assert_eq!(m, "bet.open");
        Ok(bet_view())
    };
    run(
        &call,
        plan_bet_utc(&words(&["-d", "risk", "-c", "70", "x"])),
        "bet.open",
        |_, r| opened_lines(r, &utc),
        &mut &out,
    )
    .unwrap();
    let t = text_of(&out);
    assert!(t.starts_with("i1  risk at 70%\n  it breaks\n  no resolution rule recorded"), "{t}");
    assert!(t.ends_with("  settle with: lobstah settle i1 --yes|--no\n"), "{t}");
}

#[test]
fn update_prints_the_trajectory_and_withdraw_the_id() {
    let call = |_: &str, _: &Value| -> Result<Value, Failure> { Ok(bet_view()) };
    let out = Sink::default();
    run(&call, plan_update(&words(&["i1", "-c", "70", "why"])), "bet.update", |_, r| updated_lines(r, &utc), &mut &out)
        .unwrap();
    assert_eq!(
        text_of(&out),
        "i1 now 70%\n  it breaks\n  trajectory:\n    2026-09-01   60%\n    2026-09-02   70%  saw it\n"
    );
    let out = Sink::default();
    let show = |p: &Value, _: &Value| vec![withdrew_line(p["id"].as_str().unwrap_or_default())];
    run(&call, plan_withdraw(&words(&["i1"])), "bet.withdraw", show, &mut &out).unwrap();
    assert_eq!(text_of(&out), "withdrew i1; it will not be scored\n");
}

#[test]
fn bets_prints_the_score_with_the_noise_note() {
    // no-mut: the outcome is added to the view
    let mut held = bet_view();
    held["outcome"] = json!(true);
    let cal = json!({"domain": "risk", "resolved": 1, "open": 0, "revised": 1, "correct": 1, "brier": 0.09, "final_brier": 0.09, "mean_confidence": 0.7, "accuracy": 1.0});
    let lines = list_lines(&json!({"bets": [held], "calibrations": [cal]}), &utc).join("\n");
    assert!(
        lines.starts_with("held     risk          70%  it breaks\n         i1\n         moved 60% -> 70%"),
        "{lines}"
    );
    assert!(lines.contains("risk                1  0.090  0.090        1   70%    100%"), "{lines}");
    assert!(lines.contains("Only 1 settled so far."), "{lines}");
    let none = list_lines(&json!({"bets": [bet_view()], "calibrations": []}), &utc).join("\n");
    assert!(none.contains("Nothing settled yet, so there is no score."), "{none}");
    assert!(list_lines(&json!({}), &utc).join("\n").starts_with("no predictions recorded yet"));
}

#[test]
fn a_daemon_error_is_returned_and_help_prints() {
    let call = |_: &str, _: &Value| -> Result<Value, Failure> { Err("db: no such bet: z".into()) };
    let out = Sink::default();
    let e = run(&call, plan_settle(&words(&["z", "--yes"])), "bet.settle", |_, r| settled_lines(r), &mut &out);
    assert_eq!(e.unwrap_err().to_string(), "db: no such bet: z");
    run(&call, plan_bets(&words(&["-h"])), "bet.list", |_, r| list_lines(r, &utc), &mut &out).unwrap();
    assert!(text_of(&out).starts_with("bets: list recorded predictions"));
}

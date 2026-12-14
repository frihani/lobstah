//! The `bets` phase of `lobstah maintain` (SPEC 68.13, PARITY C5): open predictions past their date.
//!
//! It only reads `bet.list`. It never settles a bet: time must not write an outcome.

use lobstah_core::bet::percent;
use serde_json::{Value, json};

use super::Failure;
use crate::find_cmd::{Highlight, clean, safe_error};
use crate::timefmt;

/// What the phase found: the text lines and the JSON object for `--json`.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub lines: Vec<String>,
    pub json: Value,
}

const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// How long ago, in the words of the Go `humanAge`.
fn age(secs: i64) -> String {
    let (days, hours, mins) = (secs / DAY, secs / HOUR, secs / MINUTE);
    if days >= 14 {
        format!("{} weeks", days / 7)
    } else if days >= 1 {
        plural(days, "day", "days")
    } else if hours >= 1 {
        plural(hours, "hour", "hours")
    } else if mins >= 1 {
        plural(mins, "minute", "minutes")
    } else {
        "less than a minute".to_owned()
    }
}

/// The due time in seconds. A bare date counts as the start of that day.
fn due_secs(text: &str) -> Option<i64> {
    if text.len() == 10 { timefmt::epoch_secs(&format!("{text}T00:00:00")) } else { timefmt::epoch_secs(text) }
}

fn finding(bet: &Value, now: i64) -> Option<(String, Value)> {
    let due = due_secs(bet["due_at"].as_str()?)?;
    if due > now {
        return None;
    }
    let claim = clean(bet["claim"].as_str().unwrap_or_default(), Highlight::Off);
    let domain = clean(bet["domain"].as_str().unwrap_or_default(), Highlight::Off);
    let id = clean(bet["id"].as_str().unwrap_or_default(), Highlight::Off);
    let detail = format!(
        "{domain}, called at {}%, due {} ago",
        percent(bet["confidence"].as_f64().unwrap_or(0.0)),
        age(now - due)
    );
    Some((format!("{claim}: {detail} ({id})"), json!({"title": claim, "detail": detail, "id": id})))
}

/// The lines and the JSON of the phase, from the list of open bets. `now` is Unix seconds.
pub fn report(list: &Value, now: i64) -> Found {
    let open = list["bets"].as_array().map_or(&[][..], Vec::as_slice);
    let found: Vec<(String, Value)> = open.iter().filter_map(|b| finding(b, now)).collect();
    let summary = if open.is_empty() {
        "no predictions recorded".to_owned()
    } else if found.is_empty() {
        format!("{} open, none overdue", open.len())
    } else {
        format!(
            "{} of {} open {} ready to settle",
            found.len(),
            open.len(),
            if found.len() == 1 { "prediction" } else { "predictions" }
        )
    };
    let json = json!({"findings": found.iter().map(|(_, j)| j.clone()).collect::<Vec<_>>(), "summary": summary});
    let lines = found.into_iter().map(|(l, _)| l).chain(std::iter::once(summary)).collect();
    Found { lines, json }
}

/// Runs the phase when no phase is named or `bets` is named. Asks the daemon for the open bets, and only that.
pub fn phase_if(
    only: Option<&str>,
    call: &dyn Fn(&str, &Value) -> Result<Value, Failure>,
    now: i64,
) -> Result<Option<Found>, Failure> {
    if only.is_some_and(|p| p != "bets") {
        return Ok(None);
    }
    let list = call("bet.list", &json!({"all": false})).map_err(safe_error)?;
    Ok(Some(report(&list, now)))
}

/// The clock of the phase: now, in Unix seconds. A clock before 1970 gives 0.
pub fn now_secs() -> i64 {
    timefmt::epoch_secs(&timefmt::now_rfc3339()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn bet(id: &str, due: Option<i64>) -> Value {
        let mut b = json!({"id": id, "claim": "it ships", "domain": "risk", "confidence": 0.7}); // no-mut: due is optional
        if let Some(d) = due {
            b["due_at"] = json!(timefmt::rfc3339(d));
        }
        b
    }

    #[test]
    fn an_overdue_open_bet_is_a_finding_and_the_others_are_not() {
        let list = json!({"bets": [bet("a", Some(NOW - 3 * DAY)), bet("b", Some(NOW + DAY)), bet("c", None)]});
        let got = report(&list, NOW);
        assert_eq!(
            got.lines,
            ["it ships: risk, called at 70%, due 3 days ago (a)", "1 of 3 open prediction ready to settle"]
        );
        assert_eq!(got.json["findings"][0]["id"], "a");
    }

    #[test]
    fn the_summary_covers_none_recorded_and_none_overdue() {
        assert_eq!(report(&json!({}), NOW).lines, ["no predictions recorded"]);
        let got = report(&json!({"bets": [bet("a", Some(NOW + 1))]}), NOW);
        assert_eq!(got.lines, ["1 open, none overdue"]);
        assert_eq!(report(&json!({"bets": [bet("a", Some(NOW))]}), NOW).lines.len(), 2, "due now counts as overdue");
    }

    #[test]
    fn age_uses_the_words_of_the_original() {
        let words: Vec<String> = [20, 90, 7_200, DAY, 14 * DAY].iter().map(|s| age(*s)).collect();
        assert_eq!(words, ["less than a minute", "1 minute", "2 hours", "1 day", "2 weeks"]);
    }

    #[test]
    fn a_bare_date_is_the_start_of_that_day() {
        assert_eq!(due_secs("2026-12-01"), timefmt::epoch_secs("2026-12-01T00:00:00"));
        assert_eq!(due_secs("junk"), None);
    }

    #[test]
    fn the_phase_asks_for_open_bets_only_and_skips_when_another_phase_is_named() {
        let calls = std::cell::RefCell::new(Vec::new());
        let call = |m: &str, p: &Value| -> Result<Value, Failure> {
            calls.borrow_mut().push((m.to_owned(), p.clone()));
            Ok(json!({"bets": [bet("a", Some(NOW - 1))]}))
        };
        assert_eq!(phase_if(Some("links"), &call, NOW).unwrap(), None);
        assert!(calls.borrow().is_empty());
        let got = phase_if(Some("bets"), &call, NOW).unwrap().unwrap();
        assert_eq!(got.lines.len(), 2);
        assert_eq!(*calls.borrow(), [("bet.list".to_owned(), json!({"all": false}))]);
        assert!(phase_if(None, &call, NOW).unwrap().is_some());
    }

    #[test]
    fn a_daemon_error_fails_the_phase() {
        let call = |_: &str, _: &Value| -> Result<Value, Failure> { Err("down".into()) };
        assert!(phase_if(None, &call, NOW).is_err());
    }
}

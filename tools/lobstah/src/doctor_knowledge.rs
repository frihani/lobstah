//! The `doctor` Knowledge checks: the search index and the recorded predictions (PARITY C5).
//!
//! Both need the daemon and neither is needed to run a session, so none of them fails. They ok, warn or skip.

use serde_json::{Value, json};

use crate::doctor_checks::Check;
use crate::timefmt;

/// A search index older than this suggests the maintenance cycle does not run.
const STALE_AFTER_SECS: i64 = 48 * 3_600;

const INDEX: &str = "search index";
const BETS: &str = "predictions";

/// The daemon call the checks use: method and params in, the result or the error text out.
pub type Ask<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, String>;

fn hours(secs: i64) -> String {
    let (days, hours) = (secs / 86_400, secs / 3_600);
    if days >= 1 { format!("{days}d") } else { format!("{hours}h") }
}

fn index(ask: Ask<'_>, now: i64) -> Check {
    let got = match ask("search.query", &json!({"query": "lobstah", "limit": 1})) {
        Ok(v) => v,
        Err(e) => {
            return Check::warn(INDEX, format!("could not be read: {e}"), "run `lobstah doctor` again".to_owned());
        }
    };
    let rows = got["index_rows"].as_u64().unwrap_or(0);
    if got["index_empty"].as_bool() == Some(true) || rows == 0 {
        let fix = "run `lobstah maintain --phase index`, or `lobstah find --reindex <words>`";
        return Check::warn(INDEX, "not built yet; `lobstah find` falls back to scanning".to_owned(), fix.to_owned());
    }
    let at = got["rebuilt_at"].as_str().and_then(timefmt::epoch_secs);
    let age = at.map_or(0, |t| now - t);
    let detail = format!("{rows} rows, rebuilt {} ago", hours(age));
    if age > STALE_AFTER_SECS {
        return Check::warn(
            INDEX,
            format!("{detail}; the maintenance cycle may not be running"),
            "run `lobstah maintain`".to_owned(),
        );
    }
    Check::ok(INDEX, detail)
}

fn overdue(bet: &Value, now: i64) -> bool {
    let due = bet["due_at"].as_str().map(|t| if t.len() == 10 { format!("{t}T00:00:00") } else { t.to_owned() });
    bet["outcome"].is_null() && due.and_then(|t| timefmt::epoch_secs(&t)).is_some_and(|t| t < now)
}

fn predictions(ask: Ask<'_>, now: i64) -> Check {
    let got = match ask("bet.list", &json!({"all": true})) {
        Ok(v) => v,
        Err(e) => return Check::warn(BETS, format!("could not be read: {e}"), "run `lobstah doctor` again".to_owned()),
    };
    let list = got["bets"].as_array().map_or(&[][..], Vec::as_slice);
    let settled = list.iter().filter(|b| !b["outcome"].is_null()).count();
    let open = list.len() - settled;
    let late = list.iter().filter(|b| overdue(b, now)).count();
    if list.is_empty() {
        Check::skip(BETS, "none recorded; `lobstah bet` starts one")
    } else if late > 0 {
        let detail = format!("{open} open, {settled} settled, {late} past due and waiting to be settled");
        Check::warn(BETS, detail, "run `lobstah bets`, then `lobstah settle <id> --yes|--no`".to_owned())
    } else {
        Check::ok(BETS, format!("{open} open, {settled} settled"))
    }
}

/// The checks, in report order. `ask` is the daemon call and `now` is Unix seconds. An unreachable daemon gives one skip.
pub fn checks(reachable: bool, ask: Ask<'_>, now: i64) -> Vec<Check> {
    if !reachable {
        return vec![Check::skip(INDEX, "the daemon is not running, so the index cannot be read")];
    }
    vec![index(ask, now), predictions(ask, now)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor_checks::Status;

    const NOW: i64 = 1_800_000_000;

    fn stamp(ago: i64) -> String {
        timefmt::rfc3339(NOW - ago)
    }

    fn run(search: &Result<Value, String>, bets: &Result<Value, String>) -> Vec<(Status, String)> {
        let ask = |m: &str, _: &Value| if m == "search.query" { search.clone() } else { bets.clone() };
        checks(true, &ask, NOW).into_iter().map(|c| (c.status, c.detail)).collect()
    }

    #[test]
    fn a_fresh_index_and_open_bets_are_ok() {
        let search = json!({"index_rows": 12, "rebuilt_at": stamp(3_600)});
        let bets = json!({"bets": [{"id": "a", "due_at": stamp(-86_400)}, {"id": "b", "outcome": true}]});
        assert_eq!(
            run(&Ok(search), &Ok(bets)),
            [(Status::Ok, "12 rows, rebuilt 1h ago".to_owned()), (Status::Ok, "1 open, 1 settled".to_owned())]
        );
    }

    #[test]
    fn an_empty_or_stale_index_and_an_overdue_bet_warn() {
        let bets = json!({"bets": [{"id": "a", "due_at": stamp(86_400)}]});
        let got = run(&Ok(json!({"index_empty": true})), &Ok(bets.clone()));
        assert_eq!(got[0].0, Status::Warn);
        assert_eq!(
            (got[1].0, got[1].1.as_str()),
            (Status::Warn, "1 open, 0 settled, 1 past due and waiting to be settled")
        );
        let stale = run(&Ok(json!({"index_rows": 3, "rebuilt_at": stamp(3 * 86_400)})), &Ok(bets));
        assert_eq!(stale[0].0, Status::Warn);
        assert!(stale[0].1.starts_with("3 rows, rebuilt 3d ago; the maintenance"));
    }

    #[test]
    fn a_failed_call_warns_and_no_bets_skip() {
        let got = run(&Err("boom".into()), &Err("down".into()));
        assert_eq!(
            got,
            [
                (Status::Warn, "could not be read: boom".to_owned()),
                (Status::Warn, "could not be read: down".to_owned())
            ]
        );
        let none = run(&Ok(json!({"index_rows": 1})), &Ok(json!({})));
        assert_eq!(none[1].0, Status::Skip);
    }

    #[test]
    fn no_check_ever_fails_and_an_unreachable_daemon_gives_one_skip() {
        let never = |_: &str, _: &Value| -> Result<Value, String> { Err("x".into()) };
        assert!(checks(true, &never, NOW).iter().all(|c| c.status != Status::Fail));
        let got = checks(false, &never, NOW);
        assert_eq!((got.len(), got[0].status), (1, Status::Skip));
    }
}

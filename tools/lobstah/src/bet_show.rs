//! The text of the prediction commands: usage, one bet, the list and the score (PARITY C5).

use lobstah_core::bet::{NOISE_BELOW, percent};
use serde_json::Value;

use crate::find_cmd::{Highlight, clean};
use crate::timefmt;

pub const BET_USAGE: &str = "bet: record a judgment as a prediction\n\n\
usage: lobstah bet --domain <domain> --confidence <percent> [--by <date>] [--task <task>] <claim>\n\n\
  --domain      architecture | effort | risk\n\
  --confidence  1 to 99, how likely the claim is to hold\n\
  --by          when it should be checkable, e.g. 2026-12-01\n\
  --resolves    how it will be judged: who decides, against what\n\
  --task        attribute it to a task\n\n\
  architecture  a call on direction: this approach will be the right one\n\
  effort        a size or duration estimate\n\
  risk          a predicted failure mode: this will break in this way\n\n\
Write the claim so it can be judged true or false later. \"the one-shot ECS\n\
model will cost more than a pool of 20\" can be settled; \"ECS might be\n\
expensive\" cannot.\n\n\
Settle it later with: lobstah settle <id> --yes|--no";

pub const UPDATE_USAGE: &str = "update: revise the confidence in an open prediction\n\n\
usage: lobstah update <id> --confidence <percent> <what moved it>\n\n\
Revising is the point, not an admission that the first number was wrong. The\n\
forecasters Tetlock studied were separated from everyone else by updating often\n\
and in small steps as evidence arrived, and the score is computed across a\n\
prediction's whole life so that doing this pays.\n\n\
A reason is required. An unexplained revision cannot be told apart from drift.\n\n\
  lobstah update f2a1e7f4 --confidence 70 \"SOP UID index change went in late\"\n\n\
List open predictions with: lobstah bets";

pub const SETTLE_USAGE: &str = "settle: record how a prediction turned out\n\n\
usage: lobstah settle <id> --yes|--no [note]\n\n\
  --yes  the claim held\n\
  --no   it did not\n\n\
A prediction can only be settled once. The confidence was written before the\n\
answer was known, and letting an outcome be rewritten would destroy the one\n\
property that makes any of this worth measuring.\n\n\
List open predictions with: lobstah bets";

pub const WITHDRAW_USAGE: &str = "withdraw: take a prediction back without giving it an outcome\n\n\
usage: lobstah withdraw <id> [reason]\n\n\
For a prediction that was never a real judgment: a typo, a duplicate, or one\n\
made to try the tooling. Settling such a bet either way would put invented data\n\
into the score, and the score is the only reason to record any of this.\n\n\
A prediction that was a real judgment and turned out wrong is settled with\n\
--no, not withdrawn. Being wrong is the data.";

pub const BETS_USAGE: &str = "bets: list recorded predictions\n\nusage: lobstah bets [--all]\n\n  --all  include settled predictions, not only open ones";

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn safe(t: &str) -> String {
    clean(t, Highlight::Off)
}

fn pct(v: &Value, key: &str) -> u32 {
    percent(v[key].as_f64().unwrap_or(0.0))
}

/// The local calendar day of a stored RFC 3339 UTC time. `off` is the zone offset at a UTC instant.
fn day(stamp: &str, off: &dyn Fn(i64) -> i64) -> String {
    let local = timefmt::epoch_secs(stamp).map_or_else(|| stamp.to_owned(), |t| timefmt::rfc3339(t + off(t)));
    safe(&local.chars().take(10).collect::<String>())
}

/// The lines printed after `bet`.
pub fn opened_lines(bet: &Value, off: &dyn Fn(i64) -> i64) -> Vec<String> {
    let id = safe(text(bet, "id"));
    let due =
        (!text(bet, "due_at").is_empty()).then(|| format!("  check back after {}", day(text(bet, "due_at"), off)));
    let rule: Vec<String> = if text(bet, "resolves").is_empty() {
        vec![
            "  no resolution rule recorded; add one with --resolves so it".to_owned(),
            "  cannot be argued about later".to_owned(),
        ]
    } else {
        vec![format!("  resolves: {}", safe(text(bet, "resolves")))]
    };
    [
        format!("{id}  {} at {}%", safe(text(bet, "domain")), pct(bet, "confidence")),
        format!("  {}", safe(text(bet, "claim"))),
    ]
    .into_iter()
    .chain(due)
    .chain(rule)
    .chain([
        format!("  revise with: lobstah update {id} --confidence <pct> \"<what moved it>\""),
        format!("  settle with: lobstah settle {id} --yes|--no"),
    ])
    .collect()
}

/// The lines printed after `update`: the new number, then the path when it has moved.
pub fn updated_lines(bet: &Value, off: &dyn Fn(i64) -> i64) -> Vec<String> {
    let forecasts = bet["forecasts"].as_array().map_or(&[][..], Vec::as_slice);
    let path = forecasts.iter().map(|f| {
        let line = format!("    {}  {:>3}%", day(text(f, "stated_at"), off), pct(f, "confidence"));
        match text(f, "reason") {
            "" => line,
            reason => format!("{line}  {}", safe(reason)),
        }
    });
    let head = [
        format!("{} now {}%", safe(text(bet, "id")), pct(bet, "confidence")),
        format!("  {}", safe(text(bet, "claim"))),
    ];
    let trajectory = (forecasts.len() > 1).then(|| "  trajectory:".to_owned());
    head.into_iter().chain(trajectory).chain(path.filter(|_| forecasts.len() > 1)).collect()
}

/// The line printed after `withdraw`.
pub fn withdrew_line(id: &str) -> String {
    format!("withdrew {}; it will not be scored", safe(id))
}

/// The lines printed after `settle`.
pub fn settled_lines(bet: &Value) -> Vec<String> {
    let verdict = if bet["outcome"].as_bool() == Some(true) { "held" } else { "did not hold" };
    vec![
        format!("{} {verdict} (called at {}%)", safe(text(bet, "id")), pct(bet, "confidence")),
        format!("  {}", safe(text(bet, "claim"))),
    ]
}

fn bet_lines(b: &Value, off: &dyn Fn(i64) -> i64) -> Vec<String> {
    let state = match b["outcome"].as_bool() {
        None => "open",
        Some(true) => "held",
        Some(false) => "missed",
    };
    let due = if b["outcome"].is_null() && !text(b, "due_at").is_empty() {
        format!("  due {}", day(text(b, "due_at"), off))
    } else {
        String::new()
    };
    let forecasts = b["forecasts"].as_array().map_or(&[][..], Vec::as_slice);
    let moved = (forecasts.len() > 1).then(|| {
        let steps: Vec<String> = forecasts.iter().map(|f| format!("{}%", pct(f, "confidence"))).collect();
        format!("         moved {}", steps.join(" -> "))
    });
    let resolves =
        (!text(b, "resolves").is_empty()).then(|| format!("         resolves: {}", safe(text(b, "resolves"))));
    let note = (!text(b, "note").is_empty()).then(|| format!("         {}", safe(text(b, "note"))));
    [
        format!("{state:<8} {:<12} {:>3}%  {}", safe(text(b, "domain")), pct(b, "confidence"), safe(text(b, "claim"))),
        format!("         {}{due}", safe(text(b, "id"))),
    ]
    .into_iter()
    .chain(resolves)
    .chain(note)
    .chain(moved)
    .collect()
}

fn count(c: &Value, key: &str) -> u64 {
    c[key].as_u64().unwrap_or(0)
}

fn score_lines(cals: &[Value]) -> Vec<String> {
    let resolved = cals.iter().map(|c| count(c, "resolved")).sum::<u64>();
    if resolved == 0 {
        return vec![
            "\nNothing settled yet, so there is no score. It starts meaning".to_owned(),
            "something after a couple of dozen resolutions per domain.".to_owned(),
        ];
    }
    let f = |c: &Value, key: &str| c[key].as_f64().unwrap_or(0.0);
    let rows = cals.iter().filter(|c| count(c, "resolved") > 0).map(|c| {
        format!(
            "{:<12}  {:>7}  {:>5.3}  {:>5.3}  {:>7}  {:>3.0}%  {:>5.0}%",
            safe(text(c, "domain")),
            count(c, "resolved"),
            f(c, "brier"),
            f(c, "final_brier"),
            count(c, "revised"),
            f(c, "mean_confidence") * 100.0,
            f(c, "accuracy") * 100.0,
        )
    });
    let noise = usize::try_from(resolved).is_ok_and(|n| n < NOISE_BELOW).then(|| {
        [
            format!("\nOnly {resolved} settled so far. Treat these numbers as noise until there are"),
            "a couple of dozen per domain.".to_owned(),
        ]
    });
    ["\ndomain        settled  brier  final  revised  said  actual".to_owned()]
        .into_iter()
        .chain(rows)
        .chain([
            "\nLower brier is better. 0.250 is what always saying \"maybe\" scores,".to_owned(),
            "so anything above it is worse than having no opinion. A gap between".to_owned(),
            "\"said\" and \"actual\" is overconfidence.".to_owned(),
            "\n\"brier\" scores each forecast across its whole life; \"final\" scores only".to_owned(),
            "the last number stated. A final much better than brier means the right".to_owned(),
            "answer arrived late, so the updating is worth doing sooner.".to_owned(),
        ])
        .chain(noise.into_iter().flatten())
        .collect()
}

/// The lines printed after `bets`: each bet, then the score.
pub fn list_lines(result: &Value, off: &dyn Fn(i64) -> i64) -> Vec<String> {
    let bets = result["bets"].as_array().map_or(&[][..], Vec::as_slice);
    if bets.is_empty() {
        return vec![
            "no predictions recorded yet".to_owned(),
            "  record one with: lobstah bet --domain risk --confidence 70 \"<claim>\"".to_owned(),
        ];
    }
    let cals = result["calibrations"].as_array().map_or(&[][..], Vec::as_slice);
    bets.iter().flat_map(|b| bet_lines(b, off)).chain(score_lines(cals)).collect()
}

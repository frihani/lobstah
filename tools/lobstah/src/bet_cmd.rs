//! `lobstah bet`, `update`, `settle`, `withdraw` and `bets` (PARITY C5). Each is a thin call to the daemon.
//!
//! The daemon is the one writer. `--by` and every shown date use the local zone. Every error exits 1.

use std::error::Error;
use std::io::Write;

use clap::Args;
use lobstah_claude::hooks::HookEnv;
use lobstah_core::bet::{self, Domain};
use lobstah_core::{recur, search};
use serde_json::{Value, json};

use crate::bet_show::{
    BET_USAGE, BETS_USAGE, SETTLE_USAGE, UPDATE_USAGE, WITHDRAW_USAGE, list_lines, opened_lines, settled_lines,
    updated_lines, withdrew_line,
};
use crate::current;
use crate::find_cmd::safe_error;
use crate::hook_permission::start::offset_fn;
use crate::output;

type Failure = Box<dyn Error>;
/// The zone offset in seconds east of UTC at a UTC instant.
type Off<'a> = &'a dyn Fn(i64) -> i64;
type Call<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, Failure>;

/// The words of one prediction command. Each command parses its own flags so its errors match the spec.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct BetWords {
    /// Flags and words
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    words: Vec<String>,
}

/// What a command parsed to.
#[derive(Debug, PartialEq)]
enum Plan {
    Help(&'static str),
    Call(Value),
}

fn is_zero(n: f64) -> bool {
    n.abs() < f64::MIN_POSITIVE
}

/// A typed percent as a probability. `70` and `0.7` are the same.
fn confidence_of(cmd: &str, typed: &str) -> Result<f64, Failure> {
    let n: f64 = typed.parse().map_err(|_| format!("{cmd}: confidence {typed:?} is not a number"))?;
    Ok(bet::probability(n))
}

/// A `YYYY-MM-DD` date as the RFC 3339 UTC time of its local midnight. The offset is taken at that day itself.
fn due_of(typed: &str, off: Off<'_>) -> Result<String, Failure> {
    let secs = if typed.len() == 10 { recur::parse_due(typed).ok() } else { None };
    let local = |m: i64| {
        let guess = m - off(m);
        m - off(guess)
    };
    secs.map(local)
        .map(search::rfc3339)
        .ok_or_else(|| format!("bet: --by {typed:?} is not a date like 2026-12-01").into())
}

/// Splits `name=value` for a name in `valued`. Other words stay whole.
fn split_flag<'a>(arg: &'a str, valued: &[&str]) -> (&'a str, Option<&'a str>) {
    match arg.split_once('=') {
        Some((name, value)) if valued.contains(&name) => (name, Some(value)),
        _ => (arg, None),
    }
}

/// Refuses a confidence outside 0 to 100 exclusive, including NaN and infinity.
fn check_range(cmd: &str, confidence: f64) -> Result<(), Failure> {
    if bet::valid_confidence(confidence) {
        return Ok(());
    }
    Err(format!("{cmd}: confidence must sit between 0 and 100 exclusive; certainty is not a prediction").into())
}

#[derive(Default)]
struct BetDraft {
    domain: String,
    confidence: Option<f64>,
    due_at: String,
    resolves: String,
    selector: String,
    claim: Vec<String>,
}

const BET_FLAGS: [&str; 9] =
    ["--domain", "-d", "--confidence", "-c", "--by", "--due", "--resolves", "--criterion", "--task"];

fn scan_bet(rest: &[String], acc: BetDraft, off: Off<'_>) -> Result<Option<BetDraft>, Failure> {
    let Some((head, tail)) = rest.split_first() else { return Ok(Some(acc)) };
    let (name, inline) = split_flag(head, &BET_FLAGS);
    if matches!(name, "--help" | "-h") {
        return Ok(None);
    }
    if !BET_FLAGS.contains(&name) {
        if head.starts_with("--") {
            return Err(format!("bet: unknown flag {head}").into());
        }
        return scan_bet(tail, BetDraft { claim: acc.claim.into_iter().chain([head.clone()]).collect(), ..acc }, off);
    }
    let (value, after) = match (inline, tail.split_first()) {
        (Some(v), _) => (v.to_owned(), tail),
        (None, Some((v, after))) => (v.clone(), after),
        (None, None) => return Err(format!("bet: {name} needs a value").into()),
    };
    let next = match name {
        "--domain" | "-d" => BetDraft { domain: value, ..acc },
        "--confidence" | "-c" => BetDraft { confidence: Some(confidence_of("bet", &value)?), ..acc },
        "--by" | "--due" => BetDraft { due_at: due_of(&value, off)?, ..acc },
        "--resolves" | "--criterion" => BetDraft { resolves: value, ..acc },
        _ => BetDraft { selector: value, ..acc },
    };
    scan_bet(after, next, off)
}

fn plan_bet(words: &[String], off: Off<'_>) -> Result<Plan, Failure> {
    let Some(d) = scan_bet(words, BetDraft::default(), off)? else { return Ok(Plan::Help(BET_USAGE)) };
    let claim = d.claim.join(" ");
    let confidence = d.confidence.unwrap_or(0.0);
    if claim.trim().is_empty() || d.domain.is_empty() || is_zero(confidence) {
        return Err(BET_USAGE.into());
    }
    if Domain::parse(&d.domain).is_none() {
        let names: Vec<&str> = Domain::ALL.iter().map(|x| x.as_str()).collect();
        return Err(format!("bet: unknown domain {:?}, want one of {}", d.domain, names.join(", ")).into());
    }
    check_range("bet", confidence)?;
    Ok(Plan::Call(json!({
        "claim": claim, "domain": d.domain, "confidence": confidence, "resolves": d.resolves,
        "selector": d.selector, "due_at": d.due_at,
    })))
}

#[derive(Default)]
struct UpdateDraft {
    id: String,
    confidence: Option<f64>,
    reason: Vec<String>,
}

fn scan_update(rest: &[String], acc: UpdateDraft) -> Result<Option<UpdateDraft>, Failure> {
    let Some((head, tail)) = rest.split_first() else { return Ok(Some(acc)) };
    let (name, inline) = split_flag(head, &["--confidence", "-c"]);
    match name {
        "--help" | "-h" => Ok(None),
        "--confidence" | "-c" => {
            let (value, after) = match (inline, tail.split_first()) {
                (Some(v), _) => (v.to_owned(), tail),
                (None, Some((v, after))) => (v.clone(), after),
                (None, None) => return Err(format!("update: {name} needs a value").into()),
            };
            scan_update(after, UpdateDraft { confidence: Some(confidence_of("update", &value)?), ..acc })
        }
        _ if head.starts_with("--") => Err(format!("update: unknown flag {head}").into()),
        _ if acc.id.is_empty() => scan_update(tail, UpdateDraft { id: head.clone(), ..acc }),
        _ => scan_update(tail, UpdateDraft { reason: acc.reason.into_iter().chain([head.clone()]).collect(), ..acc }),
    }
}

fn plan_update(words: &[String]) -> Result<Plan, Failure> {
    let Some(d) = scan_update(words, UpdateDraft::default())? else { return Ok(Plan::Help(UPDATE_USAGE)) };
    let reason = d.reason.join(" ");
    let confidence = d.confidence.unwrap_or(0.0);
    if d.id.is_empty() || is_zero(confidence) || reason.trim().is_empty() {
        return Err(UPDATE_USAGE.into());
    }
    check_range("update", confidence)?;
    Ok(Plan::Call(json!({"id": d.id, "confidence": confidence, "reason": reason})))
}

#[derive(Default)]
struct SettleDraft {
    id: String,
    held: Option<bool>,
    note: Vec<String>,
}

fn scan_settle(rest: &[String], acc: SettleDraft) -> Result<Option<SettleDraft>, Failure> {
    let Some((head, tail)) = rest.split_first() else { return Ok(Some(acc)) };
    match head.as_str() {
        "--help" | "-h" => Ok(None),
        "--yes" | "--held" | "--true" => scan_settle(tail, SettleDraft { held: Some(true), ..acc }),
        "--no" | "--missed" | "--false" => scan_settle(tail, SettleDraft { held: Some(false), ..acc }),
        _ if head.starts_with("--") => Err(format!("settle: unknown flag {head}").into()),
        _ if acc.id.is_empty() => scan_settle(tail, SettleDraft { id: head.clone(), ..acc }),
        _ => scan_settle(tail, SettleDraft { note: acc.note.into_iter().chain([head.clone()]).collect(), ..acc }),
    }
}

fn plan_settle(words: &[String]) -> Result<Plan, Failure> {
    let Some(d) = scan_settle(words, SettleDraft::default())? else { return Ok(Plan::Help(SETTLE_USAGE)) };
    match (d.id.is_empty(), d.held) {
        (false, Some(held)) => Ok(Plan::Call(json!({"id": d.id, "held": held, "note": d.note.join(" ")}))),
        _ => Err(SETTLE_USAGE.into()),
    }
}

fn plan_withdraw(words: &[String]) -> Result<Plan, Failure> {
    let (id, reason, help) =
        words.iter().try_fold((String::new(), Vec::<String>::new(), false), |(id, reason, help), w| {
            match w.as_str() {
                "--help" | "-h" => Ok((id, reason, true)),
                _ if w.starts_with("--") => Err(format!("withdraw: unknown flag {w}")),
                _ if id.is_empty() => Ok((w.clone(), reason, help)),
                _ => Ok((id, reason.into_iter().chain([w.clone()]).collect(), help)),
            }
        })?;
    match (help, id.is_empty()) {
        (true, _) => Ok(Plan::Help(WITHDRAW_USAGE)),
        (false, true) => Err(WITHDRAW_USAGE.into()),
        (false, false) => Ok(Plan::Call(json!({"id": id, "reason": reason.join(" ")}))),
    }
}

fn plan_bets(words: &[String]) -> Result<Plan, Failure> {
    let (all, help) = words.iter().try_fold((false, false), |(all, help), w| match w.as_str() {
        "--all" => Ok((true, help)),
        "--help" | "-h" => Ok((all, true)),
        _ => Err(format!("bets: unknown argument {w}")),
    })?;
    Ok(if help { Plan::Help(BETS_USAGE) } else { Plan::Call(json!({"all": all})) })
}

fn lines_out(out: &mut impl Write, lines: &[String]) -> Result<(), Failure> {
    Ok(lines.iter().try_for_each(|l| output::line(out, l))?)
}

/// Plans a command, then calls the daemon and prints. A usage error is the error text itself.
fn run(
    call: Call<'_>,
    plan: Result<Plan, Failure>,
    method: &str,
    show: impl FnOnce(&Value, &Value) -> Vec<String>,
    out: &mut impl Write,
) -> Result<(), Failure> {
    match plan.map_err(safe_error)? {
        Plan::Help(text) => Ok(output::line(out, text)?),
        Plan::Call(params) => lines_out(out, &show(&params, &call(method, &params).map_err(safe_error)?)),
    }
}

/// The local zone offset. Only the command entries read `TZ` and the zone file.
fn local_offset() -> impl Fn(i64) -> i64 {
    offset_fn(std::env::var("TZ").ok().as_deref())
}

/// Runs `lobstah bet`.
///
/// # Errors
///
/// Fails with a `bet:` message, the usage text, or the daemon error. Control characters are removed.
pub fn run_bet(args: &BetWords, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let off = local_offset();
    run(&|m, p| current::call(env, m, p), plan_bet(&args.words, &off), "bet.open", |_, r| opened_lines(r, &off), out)
}

/// Runs `lobstah update`.
///
/// # Errors
///
/// Fails with an `update:` message, the usage text, or the daemon error.
pub fn run_update(args: &BetWords, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    run(
        &|m, p| current::call(env, m, p),
        plan_update(&args.words),
        "bet.update",
        |_, r| updated_lines(r, &local_offset()),
        out,
    )
}

/// Runs `lobstah settle`.
///
/// # Errors
///
/// Fails with a `settle:` message, the usage text, or the daemon error. A second settle is refused by the daemon.
pub fn run_settle(args: &BetWords, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    run(&|m, p| current::call(env, m, p), plan_settle(&args.words), "bet.settle", |_, r| settled_lines(r), out)
}

/// Runs `lobstah withdraw`.
///
/// # Errors
///
/// Fails with a `withdraw:` message, the usage text, or the daemon error. A settled bet is refused by the daemon.
pub fn run_withdraw(args: &BetWords, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let show = |p: &Value, _: &Value| vec![withdrew_line(p["id"].as_str().unwrap_or_default())];
    run(&|m, p| current::call(env, m, p), plan_withdraw(&args.words), "bet.withdraw", show, out)
}

/// Runs `lobstah bets`.
///
/// # Errors
///
/// Fails with `bets: unknown argument <arg>` or the daemon error.
pub fn run_bets(args: &BetWords, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    run(
        &|m, p| current::call(env, m, p),
        plan_bets(&args.words),
        "bet.list",
        |_, r| list_lines(r, &local_offset()),
        out,
    )
}

#[cfg(test)]
mod tests;

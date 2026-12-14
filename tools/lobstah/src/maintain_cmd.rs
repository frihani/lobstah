//! `lobstah maintain` (SPEC 68.13). The `stale`, `folders`, `index`, `links`, `bets`, `reminders` and `idle-sessions` phases are built.
//! A person runs it: no timer starts it.
//!
//! `--phase <name>` runs one phase. Repeat it to run several: they run in the order of the spec, each once. `--stale-after <days|duration>` sets the idle threshold, 21 days by default.
//! `--json` prints one line: `{"started_at", "dry_run", "phases": {<name>: <result>}}`. The `stale`, `folders`, `index`
//! and `links` results are `{"name", "outcome", "duration", "summary", "findings", "error"}` (empty fields left out).
//! `reminders` and `idle-sessions` keep the daemon result. JSON escapes control characters.
//! Text output: the digest of each new phase (`all`), the finding lines and the summary line of the others,
//! then `skipped` on a dry run (the spec's outcome word).

use std::error::Error;
use std::io::Write;

use clap::Args;
use lobstah_claude::hooks::HookEnv;
use serde_json::{Value, json};

use crate::find_cmd::{Highlight, clean, safe_error};
use crate::output;

mod age;
mod all;
mod folder_scan;
mod folders_phase;
mod link_scan;
mod links_phase;
mod report;
mod stale;

use report::PhaseResult;

type Failure = Box<dyn Error>;

#[path = "maintain_cmd_bets.rs"]
mod bets;

/// The phases in the order of the spec.
const PHASES: [&str; 8] = ["stale", "folders", "index", "links", "bets", "reminders", "idle-sessions", "topics"];

/// The arguments of `maintain`.
#[derive(Args, Debug)]
pub struct MaintainArgs {
    /// Report what would happen and change nothing
    #[arg(long)]
    dry_run: bool,
    /// Run a phase (repeatable): stale, folders, index, links, bets, reminders, idle-sessions or topics
    #[arg(long)]
    phase: Vec<String>,
    /// Print the result as indented JSON
    #[arg(long)]
    json: bool,
}

/// The arguments of `maintain` as the command line has them: the phase options and `--stale-after`.
#[derive(Args, Debug)]
pub struct MaintainCli {
    #[command(flatten)]
    phases: MaintainArgs,
    /// Days before open work counts as idle (21), or a duration of at least one hour such as 168h
    #[arg(long, value_name = "DAYS")]
    stale_after: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    dry_run: bool,
    json: bool,
    /// The phases named with `--phase`, in the order of the spec and each once. Empty means every phase.
    only: Vec<&'static str>,
    reminders: bool,
    idle: bool,
    /// The topic sweep (SPEC 28). It prints only when it queued a close, or when `--phase topics` names it.
    topics: bool,
}

fn plan(args: &MaintainArgs) -> Result<Plan, Failure> {
    let mut named = Vec::new(); // no-mut: each name is checked, then added
    for name in args.phase.iter().map(|p| p.trim()) {
        if !PHASES.contains(&name) {
            let shown = clean(name, Highlight::Off);
            return Err(format!("maintain: unknown phase {shown:?}, want one of {}", PHASES.join(", ")).into());
        }
        named.push(name);
    }
    let only: Vec<&'static str> = PHASES.iter().copied().filter(|p| named.contains(p)).collect();
    let on = |name: &str| only.is_empty() || only.contains(&name);
    let (reminders, idle, topics) = (on("reminders"), on("idle-sessions"), on("topics"));
    Ok(Plan { dry_run: args.dry_run, json: args.json, only, reminders, idle, topics })
}

fn titles(list: &Value, key: &str) -> Vec<Value> {
    list[key].as_array().cloned().unwrap_or_default()
}

fn prompt_of(view: &Value) -> String {
    clean(view["prompt"].as_str().unwrap_or_default(), Highlight::Off)
}

/// The finding lines and the summary of the reminders phase (SPEC 68.13).
fn reminder_lines(got: &Value, dry_run: bool) -> Vec<String> {
    let (fired, recover, failed) = (titles(got, "fired"), titles(got, "needs_recover"), titles(got, "turn_failed"));
    let mut lines: Vec<String> = fired // no-mut: the rest is appended
        .iter()
        .map(|v| {
            let via = clean(v["fired_via"].as_str().unwrap_or_default(), Highlight::Off);
            format!("reminder delivered ({via}): {}", prompt_of(v))
        })
        .collect();
    lines.extend(recover.iter().map(|v| {
        format!("reminder due, but the task needs recovery confirmation -- recover it to deliver: {}", prompt_of(v))
    }));
    lines.extend(failed.iter().map(|v| {
        format!("reminder due, but the task's last turn failed -- attach and fix it to deliver: {}", prompt_of(v))
    }));
    lines.push(if fired.is_empty() && recover.is_empty() && failed.is_empty() {
        "no reminders due".to_owned()
    } else {
        let blocked =
            if failed.is_empty() { String::new() } else { format!(", {} blocked by a failed turn", failed.len()) };
        format!("{} reminder(s) delivered, {} need recovery{blocked}", fired.len(), recover.len())
    });
    if dry_run {
        lines.push("skipped".to_owned());
    }
    lines
}

/// The finding lines and the summary of the idle-sessions phase (SPEC 68.13). Titles are cleaned.
fn idle_lines(got: &Value, dry_run: bool) -> Vec<String> {
    let stopped = titles(got, "stopped");
    let mut lines: Vec<String> = stopped // no-mut: the summary is appended
        .iter()
        .map(|v| {
            let title = clean(v["title"].as_str().unwrap_or_default(), Highlight::Off);
            format!("{title}: idle after a reminder, session stopped; the task is still open")
        })
        .collect();
    lines.push(if stopped.is_empty() {
        "no idle reminder sessions".to_owned()
    } else {
        format!("{} idle reminder session(s) stopped", stopped.len())
    });
    if dry_run {
        lines.push("skipped".to_owned());
    }
    lines
}

/// Runs the reminder, idle and topic phases, then prints them with the `extra` phases that ran before.
/// The extra phases print first. With none, the output is the one of the legacy phases alone.
fn run_plan_extra(
    call: &dyn Fn(&str, &Value) -> Result<Value, Failure>,
    plan: &Plan,
    extra: &[PhaseResult],
    started_at: &str,
    out: &mut impl Write,
) -> Result<(), Failure> {
    if !plan.json {
        extra.iter().try_for_each(|p| report::write_phase(out, p))?;
    }
    let ask = |on: bool, method: &str| -> Result<Option<Value>, Failure> {
        if on { Ok(Some(call(method, &json!({"dry_run": plan.dry_run})).map_err(safe_error)?)) } else { Ok(None) }
    };
    let bets = bets::phase_if(plan.only.is_empty() || plan.only.contains(&"bets"), call, bets::now_secs())?;
    let got = ask(plan.reminders, "reminder.fire_due")?;
    let idle = ask(plan.idle, "reminder.stop_idle")?;
    // A dry run writes nothing, so it does not call the sweep.
    let swept = if plan.topics && !plan.dry_run {
        let got = call("telegram.sweep", &json!({})).map_err(safe_error)?;
        Some(got["queued"].as_u64().unwrap_or(0))
    } else {
        None
    };
    let show_topics = plan.topics && (swept.unwrap_or(0) > 0 || !plan.only.is_empty());
    if plan.json {
        let mut phases = json!({}); // no-mut: the phases that ran are added
        for phase in extra {
            phases[phase.name] = phase.to_json();
        }
        for (name, found) in [("reminders", &got), ("idle-sessions", &idle)] {
            if let Some(found) = found {
                phases[name] = found.clone();
            }
        }
        if let Some(found) = &bets {
            phases["bets"] = found.json.clone();
        }
        if show_topics {
            phases["topics"] = swept.map_or_else(|| json!({"skipped": true}), |n| json!({"queued": n}));
        }
        let mut all = json!({"dry_run": plan.dry_run, "phases": phases}); // no-mut: the start time is added
        if !started_at.is_empty() {
            all["started_at"] = json!(started_at);
        }
        return Ok(output::line(out, &all.to_string())?);
    }
    if got.is_none()
        && idle.is_none()
        && bets.is_none()
        && !show_topics
        && let (Some(name), true) = (plan.only.first(), extra.is_empty())
    {
        output::line(out, &format!("{name}: not built"))?;
    }
    if let Some(found) = bets {
        found.lines.iter().try_for_each(|l| output::line(out, l))?;
    }
    if let Some(got) = got {
        reminder_lines(&got, plan.dry_run).iter().try_for_each(|l| output::line(out, l))?;
    }
    if let Some(idle) = idle {
        idle_lines(&idle, plan.dry_run).iter().try_for_each(|l| output::line(out, l))?;
    }
    if show_topics {
        let line = swept.map_or_else(|| "topics: skipped".to_owned(), |n| format!("{n} topic close(s) queued"));
        output::line(out, &line)?;
    }
    if plan.dry_run && !extra.is_empty() {
        output::text(out, "\n(dry run: nothing written)\n")?;
    }
    Ok(())
}

#[cfg(test)]
fn run_plan(
    call: &dyn Fn(&str, &Value) -> Result<Value, Failure>,
    plan: &Plan,
    out: &mut impl Write,
) -> Result<(), Failure> {
    run_plan_extra(call, plan, &[], "", out)
}

/// Runs `lobstah maintain`.
///
/// # Errors
///
/// Fails with an unknown phase or the daemon error. Control characters are removed.
pub fn run(args: &MaintainCli, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    all::run(args, env, out)
}

#[cfg(test)]
mod phase_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn args(phase: Option<&str>) -> MaintainArgs {
        MaintainArgs { dry_run: false, phase: phase.map(str::to_owned).into_iter().collect(), json: false }
    }

    fn view(prompt: &str, via: &str) -> Value {
        json!({"prompt": prompt, "fired_via": via})
    }

    #[test]
    fn the_plan_runs_reminders_by_default_and_by_name_and_refuses_an_unknown_phase() {
        assert!(plan(&args(None)).unwrap().reminders);
        assert!(plan(&args(Some("reminders"))).unwrap().reminders);
        assert_eq!((plan(&args(None)).unwrap().idle, plan(&args(Some("reminders"))).unwrap().idle), (true, false));
        assert_eq!(
            (plan(&args(Some("idle-sessions"))).unwrap().idle, plan(&args(Some("idle-sessions"))).unwrap().reminders),
            (true, false)
        );
        let other = plan(&MaintainArgs { dry_run: true, json: true, ..args(Some("links")) }).unwrap();
        assert_eq!((other.reminders, other.only, other.dry_run, other.json), (false, vec!["links"], true, true));
        assert!(plan(&args(Some("nope"))).is_err());
    }

    #[test]
    fn the_lines_use_the_texts_of_the_spec() {
        let got = json!({
            "fired": [view("a", "inject"), view("b", "queue")],
            "needs_recover": [view("c", "")],
            "turn_failed": [view("d", ""), view("e", "")],
        });
        assert_eq!(
            reminder_lines(&got, false),
            [
                "reminder delivered (inject): a",
                "reminder delivered (queue): b",
                "reminder due, but the task needs recovery confirmation -- recover it to deliver: c",
                "reminder due, but the task's last turn failed -- attach and fix it to deliver: d",
                "reminder due, but the task's last turn failed -- attach and fix it to deliver: e",
                "2 reminder(s) delivered, 1 need recovery, 2 blocked by a failed turn",
            ]
        );
        assert_eq!(reminder_lines(&json!({}), false), ["no reminders due"]);
        let one = json!({"fired": [view("a", "inject")]});
        assert_eq!(
            reminder_lines(&one, true),
            ["reminder delivered (inject): a", "1 reminder(s) delivered, 0 need recovery", "skipped"]
        );
    }

    #[test]
    fn stored_text_is_cleaned_before_it_prints() {
        let got = json!({"fired": [view("x\u{1b}[31my", "inject")]});
        assert_eq!(reminder_lines(&got, false)[0], "reminder delivered (inject): x [31my");
    }

    #[test]
    fn a_full_run_calls_the_reminder_and_idle_methods_and_a_named_other_phase_calls_nothing() {
        let calls = std::cell::RefCell::new(Vec::new());
        let call = |m: &str, p: &Value| -> Result<Value, Failure> {
            calls.borrow_mut().push((m.to_owned(), p.clone()));
            Ok(json!({}))
        };
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&MaintainArgs { dry_run: true, ..args(None) }).unwrap(), &mut out).unwrap();
        let want = "no predictions recorded\nno reminders due\nskipped\nno idle reminder sessions\nskipped\n";
        assert_eq!(String::from_utf8(out).unwrap(), want);
        assert_eq!(
            *calls.borrow(),
            [
                ("bet.list".to_owned(), json!({"all": false})),
                ("reminder.fire_due".to_owned(), json!({"dry_run": true})),
                ("reminder.stop_idle".to_owned(), json!({"dry_run": true}))
            ]
        );
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&args(Some("idle-sessions"))).unwrap(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "no idle reminder sessions\n");
        assert_eq!(calls.borrow().len(), 4);
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&args(Some("links"))).unwrap(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "links: not built\n");
        assert_eq!(calls.borrow().len(), 4);
    }

    #[test]
    fn the_idle_lines_use_the_texts_of_the_spec_and_clean_titles() {
        let got = json!({"stopped": [{"title": "A\u{1b}[31mB"}, {"title": "C"}]});
        assert_eq!(
            idle_lines(&got, false),
            [
                "A [31mB: idle after a reminder, session stopped; the task is still open",
                "C: idle after a reminder, session stopped; the task is still open",
                "2 idle reminder session(s) stopped"
            ]
        );
        assert_eq!(idle_lines(&json!({}), true), ["no idle reminder sessions", "skipped"]);
    }

    #[test]
    fn json_holds_each_phase_that_ran() {
        let call = |m: &str, _: &Value| -> Result<Value, Failure> {
            Ok(if m == "reminder.stop_idle" { json!({"stopped": [{"task_id": "t", "title": "T"}]}) } else { json!({}) })
        };
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&MaintainArgs { json: true, ..args(Some("idle-sessions")) }).unwrap(), &mut out).unwrap();
        let got: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(got["phases"], json!({"idle-sessions": {"stopped": [{"task_id": "t", "title": "T"}]}}));
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&MaintainArgs { json: true, ..args(None) }).unwrap(), &mut out).unwrap();
        let got: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(got["phases"]["reminders"], json!({}));
        assert!(got["phases"]["idle-sessions"]["stopped"].is_array());
    }
}

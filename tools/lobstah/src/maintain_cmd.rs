//! `lobstah maintain` (SPEC 68.13). Only the `reminders` phase is built. A person runs it: no timer starts it.
//!
//! The spec does not define `--phase` or `--json`. `--phase <name>` runs one phase, `--json` prints one object
//! `{"dry_run", "phases": {"reminders": <reminder.fire_due result>}}`. The other six phases print nothing in a
//! full run. Chosen alone with `--phase`, one prints `<name>: not built`. JSON escapes control characters.
//! Text output: the finding lines, the summary line, then `skipped` on a dry run (the spec's outcome word).

use std::error::Error;
use std::io::Write;

use clap::Args;
use lobstah_claude::hooks::HookEnv;
use serde_json::{Value, json};

use crate::current;
use crate::find_cmd::{Highlight, clean, safe_error};
use crate::output;

type Failure = Box<dyn Error>;

/// The phases in the order of the spec.
const PHASES: [&str; 7] = ["stale", "folders", "index", "links", "bets", "reminders", "idle-sessions"];

/// The arguments of `maintain`.
#[derive(Args, Debug)]
pub struct MaintainArgs {
    /// Report what would happen and change nothing
    #[arg(long)]
    dry_run: bool,
    /// Run one phase: stale, folders, index, links, bets, reminders or idle-sessions
    #[arg(long)]
    phase: Option<String>,
    /// Print the result as indented JSON
    #[arg(long)]
    json: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    dry_run: bool,
    json: bool,
    /// The phase named with `--phase`, if any.
    only: Option<String>,
    reminders: bool,
}

fn plan(args: &MaintainArgs) -> Result<Plan, Failure> {
    let only = args.phase.as_ref().map(|p| p.trim().to_owned());
    if let Some(name) = only.as_ref().filter(|n| !PHASES.contains(&n.as_str())) {
        let shown = clean(name, Highlight::Off);
        return Err(format!("maintain: unknown phase {shown}. Phases: {}", PHASES.join(", ")).into());
    }
    let reminders = only.as_deref().is_none_or(|p| p == "reminders");
    Ok(Plan { dry_run: args.dry_run, json: args.json, only, reminders })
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

fn run_plan(
    call: &dyn Fn(&str, &Value) -> Result<Value, Failure>,
    plan: &Plan,
    out: &mut impl Write,
) -> Result<(), Failure> {
    let got = if plan.reminders {
        Some(call("reminder.fire_due", &json!({"dry_run": plan.dry_run})).map_err(safe_error)?)
    } else {
        None
    };
    if plan.json {
        let phases = got.map_or_else(|| json!({}), |g| json!({"reminders": g}));
        let all = json!({"dry_run": plan.dry_run, "phases": phases});
        return Ok(output::line(out, &serde_json::to_string_pretty(&all)?)?);
    }
    if let Some(got) = got {
        reminder_lines(&got, plan.dry_run).iter().try_for_each(|l| output::line(out, l))?;
    } else if let Some(name) = &plan.only {
        output::line(out, &format!("{name}: not built"))?;
    }
    Ok(())
}

/// Runs `lobstah maintain`.
///
/// # Errors
///
/// Fails with an unknown phase or the daemon error. Control characters are removed.
pub fn run(args: &MaintainArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    run_plan(&|m, p| current::call(env, m, p), &plan(args)?, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(phase: Option<&str>) -> MaintainArgs {
        MaintainArgs { dry_run: false, phase: phase.map(str::to_owned), json: false }
    }

    fn view(prompt: &str, via: &str) -> Value {
        json!({"prompt": prompt, "fired_via": via})
    }

    #[test]
    fn the_plan_runs_reminders_by_default_and_by_name_and_refuses_an_unknown_phase() {
        assert!(plan(&args(None)).unwrap().reminders);
        assert!(plan(&args(Some("reminders"))).unwrap().reminders);
        let other = plan(&MaintainArgs { dry_run: true, json: true, ..args(Some("links")) }).unwrap();
        assert_eq!(
            (other.reminders, other.only.as_deref(), other.dry_run, other.json),
            (false, Some("links"), true, true)
        );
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
    fn a_full_run_calls_only_the_reminder_method_and_a_named_other_phase_calls_nothing() {
        let calls = std::cell::RefCell::new(Vec::new());
        let call = |m: &str, p: &Value| -> Result<Value, Failure> {
            calls.borrow_mut().push((m.to_owned(), p.clone()));
            Ok(json!({}))
        };
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&MaintainArgs { dry_run: true, ..args(None) }).unwrap(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "no reminders due\nskipped\n");
        assert_eq!(*calls.borrow(), [("reminder.fire_due".to_owned(), json!({"dry_run": true}))]);
        let mut out = Vec::new(); // no-mut: set below
        run_plan(&call, &plan(&args(Some("idle-sessions"))).unwrap(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "idle-sessions: not built\n");
        assert_eq!(calls.borrow().len(), 1);
    }
}

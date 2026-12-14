//! The runner of `maintain`: the `stale`, `folders`, `index` and `links` phases, then the others.
//!
//! The functions here take paths, the clock and the daemon call as arguments. Only [`run`] reads the environment.

use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lobstah_claude::hooks::HookEnv;
use serde_json::{Value, json};

use super::age::{DEFAULT_STALE_SECS, go_duration, parse_stale_after};
use super::folders_phase::folders;
use super::links_phase::links;
use super::report::PhaseResult;
use super::stale::{Outcome, stale};
use super::{MaintainCli, Plan, plan, run_plan_extra};
use crate::find_cmd::safe_error;
use crate::hook_permission::start as hook_start;
use crate::{agent_files, current, folders as folder_config, paths::Dirs, timefmt};

type Failure = Box<dyn Error>;

/// The phases of this runner, in the order they run.
const PHASES: [&str; 4] = ["stale", "folders", "index", "links"];

/// What the phases need from outside.
pub(super) struct Ctx<'a> {
    /// Calls a daemon method.
    pub call: &'a dyn Fn(&str, &Value) -> Result<Value, Failure>,
    /// The clock in milliseconds since the Unix epoch.
    pub clock_ms: &'a dyn Fn() -> i64,
    /// The local zone offset in seconds.
    pub offset: i64,
    pub tasks_root: Option<&'a Path>,
    pub agent_root: Option<&'a Path>,
    /// The idle threshold in seconds.
    pub stale_secs: i64,
    pub dry_run: bool,
}

fn index(ctx: &Ctx<'_>) -> Result<Outcome, Failure> {
    if ctx.dry_run {
        return Ok(Outcome::skipped("would rebuild the search index"));
    }
    let got = (ctx.call)("search.reindex", &json!({})).map_err(safe_error)?;
    let n = |key: &str| got[key].as_u64().unwrap_or(0);
    let summary = format!("indexed {} rows from {} turns and {} documents", n("rows"), n("turns"), n("documents"));
    Ok(Outcome { summary, findings: Vec::new(), skipped: false })
}

fn run_phase(ctx: &Ctx<'_>, name: &str) -> Result<Outcome, Failure> {
    let now = (ctx.clock_ms)().div_euclid(1000);
    match name {
        "stale" => {
            let list = (ctx.call)("task.list", &json!({})).map_err(safe_error)?;
            Ok(stale(&list, now, ctx.stale_secs))
        }
        "folders" => folders(ctx.tasks_root, now, ctx.stale_secs, ctx.offset),
        "index" => index(ctx),
        _ => links(ctx.tasks_root, ctx.agent_root, ctx.dry_run),
    }
}

/// Runs one phase and times it. An error becomes outcome `failed`, so the next phase still runs.
pub(super) fn timed(ctx: &Ctx<'_>, name: &'static str) -> PhaseResult {
    let started = (ctx.clock_ms)();
    let done = run_phase(ctx, name);
    let duration = go_duration((ctx.clock_ms)() - started);
    match done {
        Ok(o) => PhaseResult {
            name,
            outcome: if o.skipped { "skipped" } else { "ok" },
            duration,
            summary: o.summary,
            findings: o.findings,
            error: String::new(),
        },
        Err(e) => PhaseResult {
            name,
            outcome: "failed",
            duration,
            summary: String::new(),
            findings: Vec::new(),
            error: e.to_string(),
        },
    }
}

/// Runs the phases the plan names, then prints them with the reminder, idle and topic phases.
pub(super) fn run_all(ctx: &Ctx<'_>, plan: &Plan, out: &mut impl Write) -> Result<(), Failure> {
    let started = (ctx.clock_ms)().div_euclid(1000);
    let results: Vec<PhaseResult> = PHASES
        .iter()
        .filter(|name| plan.only.as_deref().is_none_or(|only| only == **name))
        .map(|name| timed(ctx, name))
        .collect();
    run_plan_extra(ctx.call, plan, &results, &timefmt::rfc3339(started), out)
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok()).unwrap_or(0)
}

/// The tasks root and the agent workspace folder, from the config file and the environment.
fn roots(dirs: Option<&Dirs>) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(dirs) = dirs else { return (None, None) };
    let home = std::env::var("HOME").ok();
    let tasks = match folder_config::load(&dirs.config, home.as_deref()) {
        folder_config::Loaded::Plan(r) => Some(PathBuf::from(r.root)),
        folder_config::Loaded::Absent | folder_config::Loaded::Off(_) => None,
    };
    let agent = hook_start::read_config(&dirs.config).and_then(|cfg| {
        let env = std::env::var(agent_files::WORKSPACE_ENV).ok();
        agent_files::workspace_root(&cfg, env.as_deref(), home.as_deref(), &dirs.config)
    });
    (tasks, agent)
}

/// Runs `lobstah maintain` with the real environment and clock.
pub(super) fn run(args: &MaintainCli, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let plan = plan(&args.phases)?;
    let stale_secs = args.stale_after.as_deref().map_or(Ok(DEFAULT_STALE_SECS), parse_stale_after)?;
    let dirs = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir()).ok();
    let (tasks_root, agent_root) = roots(dirs.as_ref());
    let offset = hook_start::local_now(std::env::var("TZ").ok().as_deref()) - now_ms().div_euclid(1000);
    let ctx = Ctx {
        call: &|m, p| current::call(env, m, p),
        clock_ms: &now_ms,
        offset,
        tasks_root: tasks_root.as_deref(),
        agent_root: agent_root.as_deref(),
        stale_secs,
        dry_run: plan.dry_run,
    };
    run_all(&ctx, &plan, out)
}

//! `lobstah doctor`: a read-only check of what Lobstah needs on this machine.
//!
//! It writes nothing, starts nothing and never prints the content of a file.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::doctor_checks::{self as checks, Check, DirKind, Status};
use crate::doctor_facts::{self, Facts, Ping};
use crate::doctor_telegram;
use crate::output;

mod identity;

/// How the report is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
}

impl Format {
    pub const fn from_flag(json: bool) -> Self {
        if json { Self::Json } else { Self::Text }
    }
}

/// Every check, in report order, from the facts.
pub fn evaluate(f: &Facts, version: &str) -> Vec<Check> {
    let exe = f.exe.as_deref();
    let dirs = f.dirs.as_ref().map_err(String::as_str);
    let tmux = checks::tmux(&f.tmux);
    let tmux_usable = tmux.status != Status::Fail;
    let daemon_answered = matches!(f.ping, Ping::Answer(_));
    let socket = f.socket.as_ref().map(std::path::PathBuf::as_path).map_err(String::as_str);
    let db_path = f.dirs.as_ref().ok().map(|d| d.state.join(crate::daemon::DB_NAME));
    vec![
        checks::binary(exe, version),
        checks::dir(DirKind::Config, dirs.map(|d| d.config.as_path()), f.config_env, &f.config_node),
        checks::dir(DirKind::State, dirs.map(|d| d.state.as_path()), f.state_env, &f.state_node),
        tmux,
        checks::claude(&f.claude),
        if f.dirs.is_err() {
            Check::skip("daemon", "the state dir is unknown")
        } else {
            checks::daemon(socket, &f.ping, version)
        },
        checks::database(&f.db, db_path.as_deref(), daemon_answered),
        checks::tmux_server(&f.tmux_socket, tmux_usable, &f.sessions),
        checks::claude_settings(&f.settings, exe),
        checks::tmux_options(&f.tmux_conf, exe),
        crate::doctor_service::service(&f.service, &f.installed, exe),
        checks::path_shadow(f.first_on_path.as_deref(), exe),
        crate::doctor_config::check(&f.config),
        checks::telegram(),
    ]
}

/// The text report: one line per check, and one more line for the fix of a warning or a failure.
pub fn render_text(list: &[Check]) -> String {
    let lines: Vec<String> = list
        .iter()
        .flat_map(|c| {
            let head = format!("{:<4} {:<18} {}", c.status.word(), c.name, c.detail);
            let fix = c.fix.iter().map(|f| format!("     fix: {f}"));
            std::iter::once(head).chain(fix).collect::<Vec<_>>()
        })
        .collect();
    format!("{}\n", lines.join("\n"))
}

/// The JSON report: one array of objects with `name`, `status`, `detail` and `fix`.
pub fn render_json(list: &[Check]) -> Value {
    Value::Array(
        list.iter()
            .map(|c| json!({"name": c.name, "status": c.status.word(), "detail": c.detail, "fix": c.fix}))
            .collect(),
    )
}

/// Exit 1 when a check failed, else 0. A warning does not change it.
pub fn exit_code(list: &[Check]) -> ExitCode {
    if list.iter().any(|c| c.status == Status::Fail) { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// The Knowledge checks. They ask the daemon on the socket of the facts.
fn knowledge(f: &Facts) -> Vec<Check> {
    let reachable = matches!(f.ping, Ping::Answer(_));
    let ask = |method: &str, params: &Value| match &f.socket {
        Ok(socket) => lobstah_rpc::call(socket, method, params).map_err(|e| e.to_string()),
        Err(why) => Err(why.clone()),
    };
    let now = crate::timefmt::epoch_secs(&crate::timefmt::now_rfc3339()).unwrap_or(0);
    crate::doctor_knowledge::checks(reachable, &ask, now)
}

/// Runs the checks on this machine and prints the report.
///
/// # Errors
///
/// Fails when the report cannot be written.
pub fn run(out: &mut impl Write, exe: Option<&Path>, format: Format) -> io::Result<ExitCode> {
    let lookup = |name: &str| -> Option<OsString> { std::env::var_os(name) };
    let facts = doctor_facts::gather(exe, lookup);
    let mut list = evaluate(&facts, env!("CARGO_PKG_VERSION")); // no-mut: the Telegram lines replace the placeholder
    let uid = rustix::process::getuid().as_raw();
    list.retain(|c| c.name != "telegram");
    let at = list.iter().position(|c| c.name == "config").map_or(list.len(), |p| p + 1);
    list.splice(at..at, identity::checks(&identity::gather(&facts, lookup)));
    list.extend(doctor_telegram::checks(&doctor_telegram::gather(&facts.config, lookup, uid)));
    list.extend(knowledge(&facts));
    match format {
        Format::Text => output::text(out, &render_text(&list))?,
        Format::Json => output::line(out, &render_json(&list).to_string())?,
    }
    Ok(exit_code(&list))
}

#[cfg(test)]
mod tests;

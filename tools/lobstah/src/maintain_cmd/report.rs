//! What a phase reports, and how the digest prints it as text and as JSON.

use std::io::Write;

use serde_json::{Value, json};

use super::age::plural;
use crate::find_cmd::{Highlight, clean};
use crate::output;

/// The most findings the text digest prints per phase. `--json` lists every one.
pub(super) const TEXT_LIMIT: usize = 10;

/// One thing worth a look.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Finding {
    pub task_id: String,
    pub short_id: String,
    pub title: String,
    pub detail: String,
    pub path: String,
    pub starred: bool,
}

/// What a phase did. `outcome` is `ok`, `skipped` or `failed`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PhaseResult {
    pub name: &'static str,
    pub outcome: &'static str,
    pub duration: String,
    pub summary: String,
    pub findings: Vec<Finding>,
    pub error: String,
}

impl Finding {
    /// The JSON object of a finding. An empty `path` and a false `starred` are left out.
    pub(super) fn to_json(&self) -> Value {
        let mut out = json!({ // no-mut: the optional fields follow
            "task_id": self.task_id,
            "short_id": self.short_id,
            "title": self.title,
            "detail": self.detail,
        });
        if !self.path.is_empty() {
            out["path"] = json!(self.path);
        }
        if self.starred {
            out["starred"] = json!(true);
        }
        out
    }
}

impl PhaseResult {
    /// The JSON object of a phase. Empty `findings` and an empty `error` are left out.
    pub(super) fn to_json(&self) -> Value {
        let mut out = json!({ // no-mut: the optional fields follow
            "name": self.name,
            "outcome": self.outcome,
            "duration": self.duration,
            "summary": self.summary,
        });
        if !self.findings.is_empty() {
            out["findings"] = Value::Array(self.findings.iter().map(Finding::to_json).collect());
        }
        if !self.error.is_empty() {
            out["error"] = json!(self.error);
        }
        out
    }
}

fn finding_lines(f: &Finding) -> [String; 2] {
    let lead = if f.starred { "* " } else { "  " };
    let title = clean(&f.title, Highlight::Off);
    let name =
        if f.short_id.is_empty() { title } else { format!("{:<10} {title}", clean(&f.short_id, Highlight::Off)) };
    [format!("{lead}{name}"), format!("    {}", clean(&f.detail, Highlight::Off))]
}

/// Prints one phase: the summary line, the error, at most [`TEXT_LIMIT`] findings, then the count left out.
pub(super) fn write_phase(out: &mut impl Write, phase: &PhaseResult) -> std::io::Result<()> {
    let summary = clean(&phase.summary, Highlight::Off);
    output::line(out, &format!("{}: {summary} ({})", phase.name, phase.duration))?;
    if !phase.error.is_empty() {
        output::line(out, &format!("  failed: {}", clean(&phase.error, Highlight::Off)))?;
    }
    for f in phase.findings.iter().take(TEXT_LIMIT) {
        finding_lines(f).iter().try_for_each(|l| output::line(out, l))?;
    }
    let hidden = phase.findings.len().saturating_sub(TEXT_LIMIT);
    if hidden > 0 {
        output::line(out, &format!("  and {hidden} more; --json lists every one"))?;
    }
    Ok(())
}

/// The summary for a count of findings, such as `3 open tasks idle longer than 3 weeks`.
pub(super) fn counted(n: usize, one: &'static str, many: &'static str) -> String {
    format!("{n} {}", plural(n, one, many))
}

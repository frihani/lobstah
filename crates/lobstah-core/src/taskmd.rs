//! The text of `task.md`: render it once, and later edit only its header lines.
//!
//! The header is every line before the first line that starts with `## `. The request section comes last,
//! so a prompt with `#` or `Status:` lines can never be taken for a header line.

use crate::redact::redact;
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

/// The most bytes read back from a `task.md`.
pub const MAX_READ_BYTES: usize = 256 * 1024;

/// `YYYY-MM-DD HH:MM` from an RFC 3339 time, in the zone of the input (UTC). Other text is returned as is.
#[must_use]
pub fn stamp(rfc3339: &str) -> String {
    match (rfc3339.get(..10), rfc3339.get(11..16)) {
        (Some(day), Some(time)) if rfc3339.len() >= 16 => alloc::format!("{day} {time}"),
        _ => rfc3339.to_owned(),
    }
}

/// The first file text. `prompt` is empty for a task that has none, and then there is no request section.
/// The title and the prompt pass through [`redact`], since a title comes from the prompt. The text holds no session id, tmux name, cwd or runtime id.
#[must_use]
pub fn render(title: &str, created_at: &str, origin: &str, short_id: &str, prompt: &str) -> String {
    let title = redact(&title.replace(['\n', '\r'], " "));
    let head = alloc::format!(
        "# {}\n\nCreated: {}\nOrigin: {origin}\nTask: {short_id}\nStatus: open\n",
        title.trim(),
        stamp(created_at)
    );
    match prompt.trim() {
        "" => head,
        p => alloc::format!("{head}\n## Request\n\n{}\n", redact(p)),
    }
}

/// The byte length of the header.
fn header_len(text: &str) -> usize {
    let mut at = 0; // no-mut: running offset of the line start
    for line in text.split_inclusive('\n') {
        if line.starts_with("## ") {
            return at;
        }
        at += line.len();
    }
    text.len()
}

/// True when the header has a title line and the line `Task: <short_id>`.
#[must_use]
pub fn is_task(text: &str, short_id: &str) -> bool {
    let header = text.get(..header_len(text)).unwrap_or("");
    let line = alloc::format!("Task: {short_id}");
    header.starts_with("# ") && header.lines().any(|l| l.trim_end() == line)
}

/// The text with the status changed, or `None` when nothing must change or the header is not ours.
///
/// The first header line must be exactly `Status: open` or `Status: done`, so a status a person set
/// (`blocked`, `living`) stays. For `done`, a `Completed:` line follows it. For `open`, that line goes.
#[must_use]
pub fn set_status(text: &str, done: bool, completed: &str) -> Option<String> {
    let end = header_len(text);
    let header = text.get(..end)?;
    let lines: Vec<&str> = header.split('\n').collect();
    let at = lines.iter().position(|l| l.starts_with("Status:"))?;
    let now = lines.get(at)?.trim_end();
    let want = if done { "Status: done" } else { "Status: open" };
    if now != "Status: open" && now != "Status: done" {
        return None;
    }
    let has_completed = lines.iter().any(|l| l.starts_with("Completed:"));
    if now == want && has_completed == done {
        return None;
    }
    let kept: Vec<String> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.starts_with("Completed:"))
        .flat_map(|(i, l)| {
            if i != at {
                return alloc::vec![(*l).to_owned()];
            }
            let mut v = alloc::vec![want.to_owned()]; // no-mut: one or two lines
            if done {
                v.push(alloc::format!("Completed: {completed}"));
            }
            v
        })
        .collect();
    Some(alloc::format!("{}{}", kept.join("\n"), text.get(end..)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-09-07T14:05:59Z";

    #[test]
    fn the_file_has_the_go_header_and_a_last_request_section() {
        let t = render("Fix it", AT, "Desktop", "abc123", "  do the thing\nStatus: x\n# heading\n");
        assert_eq!(
            t,
            "# Fix it\n\nCreated: 2026-09-07 14:05\nOrigin: Desktop\nTask: abc123\nStatus: open\n\n## Request\n\ndo the thing\nStatus: x\n# heading\n"
        );
        assert_eq!(
            render("T", AT, "Desktop", "abc123", " "),
            "# T\n\nCreated: 2026-09-07 14:05\nOrigin: Desktop\nTask: abc123\nStatus: open\n"
        );
    }

    #[test]
    fn the_identity_line_must_be_in_the_header() {
        let t = render("T", AT, "Desktop", "abc123", "Task: zzz999");
        assert!(is_task(&t, "abc123") && !is_task(&t, "zzz999"));
        assert!(!is_task("# T\n\n## Request\n\nTask: abc123\n", "abc123"));
        assert!(!is_task("Task: abc123\n", "abc123"));
    }

    #[test]
    fn done_and_reopen_edit_only_the_header() {
        let t = render("T", AT, "Desktop", "abc123", "Status: open\n# x\nCompleted: never");
        let done = set_status(&t, true, "2026-09-08 09:00").unwrap_or_default();
        assert!(done.contains("Status: done\nCompleted: 2026-09-08 09:00\n\n## Request"));
        assert!(done.ends_with("Status: open\n# x\nCompleted: never\n"));
        assert_eq!(set_status(&done, true, "x"), None);
        assert_eq!(set_status(&done, false, "x").unwrap_or_default(), t);
    }

    #[test]
    fn a_person_status_or_a_bad_file_stays() {
        assert_eq!(set_status("# T\n\nStatus: living\n", true, "x"), None);
        assert_eq!(set_status("# T\n\nStatus: open - wait\n", true, "x"), None);
        assert_eq!(set_status("no header at all\n", true, "x"), None);
    }
}

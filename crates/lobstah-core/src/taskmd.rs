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

/// `YYYY-MM-DD HH:MM UTC` from an RFC 3339 time that ends in `Z`. Other text is returned as is.
#[must_use]
pub fn stamp(rfc3339: &str) -> String {
    match (rfc3339.get(..10), rfc3339.get(11..16)) {
        (Some(day), Some(time)) if rfc3339.len() >= 16 && rfc3339.ends_with('Z') => alloc::format!("{day} {time} UTC"),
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

/// The line end of a line: `\r\n`, `\n` or none.
fn eol(line: &str) -> &str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

/// The text with the status changed, or `None` when nothing must change or the header is not ours.
///
/// Only the first `Status:` line of the header and a `Completed:` line right after it change.
/// That line must be exactly `Status: open` or `Status: done`, so a status a person set (`blocked`, `living`) stays.
/// For `done`, a `Completed:` line follows it. For `open`, that line goes. The new lines keep the line end of the old ones.
#[must_use]
pub fn set_status(text: &str, done: bool, completed: &str) -> Option<String> {
    let end = header_len(text);
    let lines: Vec<&str> = text.get(..end)?.split_inclusive('\n').collect();
    let at = lines.iter().position(|l| l.starts_with("Status:"))?;
    let status = *lines.get(at)?;
    let now = status.trim_end();
    let want = if done { "Status: done" } else { "Status: open" };
    if now != "Status: open" && now != "Status: done" {
        return None;
    }
    let old = lines.get(at + 1).copied().filter(|l| l.starts_with("Completed:"));
    if now == want && old.is_some() == done {
        return None;
    }
    // A last line with no line end gets one only while another line follows it.
    let tail = old.map_or_else(|| eol(status), eol);
    let first = if done && eol(status).is_empty() {
        "\n"
    } else if done {
        eol(status)
    } else {
        tail
    };
    let added = if done { alloc::format!("Completed: {completed}{tail}") } else { String::new() };
    let before = lines.get(..at)?.concat();
    let after = lines.get(at + 1 + usize::from(old.is_some())..)?.concat();
    Some(alloc::format!("{before}{want}{first}{added}{after}{}", text.get(end..)?))
}

/// True when the header `Status:` line is exactly `Status: open` or `Status: done`. Any other word (such as `living`) is not.
#[must_use]
pub fn movable_status(text: &str) -> bool {
    let header = text.get(..header_len(text)).unwrap_or("");
    header
        .lines()
        .find(|l| l.starts_with("Status:"))
        .is_some_and(|l| matches!(l.trim_end(), "Status: open" | "Status: done"))
}

/// The text with the first line `# <title>` replaced. The title is redacted as in [`render`].
/// `None` when the first line is not a `# ` heading or the text would not change.
#[must_use]
pub fn set_title(text: &str, title: &str) -> Option<String> {
    let first = text.split_inclusive('\n').next()?;
    if !first.starts_with("# ") {
        return None;
    }
    let title = redact(&title.replace(['\n', '\r'], " "));
    let line = alloc::format!("# {}{}", title.trim(), eol(first));
    (line != first).then(|| alloc::format!("{line}{}", text.get(first.len()..).unwrap_or("")))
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
            "# Fix it\n\nCreated: 2026-09-07 14:05 UTC\nOrigin: Desktop\nTask: abc123\nStatus: open\n\n## Request\n\ndo the thing\nStatus: x\n# heading\n"
        );
        assert_eq!(
            render("T", AT, "Desktop", "abc123", " "),
            "# T\n\nCreated: 2026-09-07 14:05 UTC\nOrigin: Desktop\nTask: abc123\nStatus: open\n"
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
    fn a_short_id_that_is_a_prefix_of_another_does_not_match() {
        let t = render("T", AT, "Desktop", "abc123", "");
        assert!(is_task(&t, "abc123") && !is_task(&t, "abc1234") && !is_task(&t, "abc12"));
        assert!(!is_task(&render("T", AT, "Desktop", "abc1234", ""), "abc123"));
    }

    #[test]
    fn done_and_reopen_edit_only_the_header() {
        let t = render("T", AT, "Desktop", "abc123", "Status: open\n# x\nCompleted: never");
        let done = set_status(&t, true, "2026-09-08 09:00 UTC").unwrap_or_default();
        assert!(done.contains("Status: done\nCompleted: 2026-09-08 09:00 UTC\n\n## Request"));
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

    #[test]
    fn only_the_status_line_and_the_completed_line_after_it_change() {
        let own = "# T\nTask: a\nStatus: open\nCompleted: mine\nStatus: x\n";
        assert_eq!(
            set_status(own, true, "D").unwrap_or_default(),
            "# T\nTask: a\nStatus: done\nCompleted: D\nStatus: x\n"
        );
        let later = "# T\nTask: a\nStatus: done\nOrigin: x\nCompleted: mine\n";
        assert_eq!(
            set_status(later, false, "D").unwrap_or_default(),
            "# T\nTask: a\nStatus: open\nOrigin: x\nCompleted: mine\n"
        );
    }

    #[test]
    fn done_then_reopen_gives_back_the_bytes_for_lf_crlf_and_no_final_newline() {
        for open in [
            "# T\n\nTask: a\nStatus: open\nOrigin: x\n\n## Request\n\nq\n",
            "# T\r\n\r\nTask: a\r\nStatus: open\r\nOrigin: x\r\n\r\n## Request\r\n\r\nq\r\n",
            "# T\nTask: a\nStatus: open",
            "# T\r\nTask: a\r\nStatus: open",
        ] {
            let done = set_status(open, true, "D UTC").unwrap_or_default();
            assert!(done.contains("Status: done") && done.contains("Completed: D UTC"), "{done:?}");
            assert_eq!(set_status(&done, false, "x").unwrap_or_default(), open);
        }
        assert_eq!(
            set_status("# T\r\nTask: a\r\nStatus: open\r\n", true, "D").unwrap_or_default(),
            "# T\r\nTask: a\r\nStatus: done\r\nCompleted: D\r\n"
        );
        assert_eq!(set_status("# T\nStatus: open", true, "D").unwrap_or_default(), "# T\nStatus: done\nCompleted: D");
    }

    #[test]
    fn a_header_from_before_the_zone_mark_is_still_edited() {
        let old = "# T\n\nCreated: 2026-09-07 14:05\nTask: a\nStatus: open\n";
        let done = set_status(old, true, &stamp(AT)).unwrap_or_default();
        assert_eq!(done, "# T\n\nCreated: 2026-09-07 14:05\nTask: a\nStatus: done\nCompleted: 2026-09-07 14:05 UTC\n");
        assert_eq!(stamp("2026-09-07T14:05:59+02:00"), "2026-09-07T14:05:59+02:00");
    }

    #[test]
    fn only_open_and_done_are_movable() {
        for (status, want) in [("open", true), ("done", true), ("living", false), ("blocked", false), ("Open", false)] {
            let t =
                render("T", AT, "Desktop", "abc123", "").replace("Status: open", &alloc::format!("Status: {status}"));
            assert_eq!(movable_status(&t), want, "{status}");
        }
        assert!(!movable_status("# T\nTask: a\n"));
        assert!(!movable_status("# T\n\n## Request\n\nStatus: open\n"));
    }

    #[test]
    fn the_title_line_is_replaced_and_the_rest_is_kept() {
        let t = render("Old", AT, "Desktop", "abc123", "body");
        let got = set_title(&t, "New  name").unwrap_or_default();
        assert_eq!(got, t.replacen("# Old\n", "# New  name\n", 1));
        assert_eq!(set_title(&t, "Old"), None);
        assert_eq!(set_title("no heading\n", "x"), None);
        assert!(set_title(&t, "a\nb").is_some_and(|g| g.starts_with("# a b\n")));
    }
}

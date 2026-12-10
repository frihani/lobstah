//! The text of a plan approval card (SPEC 27, 46). The plan is redacted first, then cut to fit one message.

use alloc::string::String;
use alloc::vec::Vec;

use super::outgoing::Outgoing;

/// The first line of the card.
pub const ASK_LINE: &str = "Claude asks to approve a plan:";
/// The note for a plan that Claude shows in the terminal.
pub const NOTE_LINE: &str = "Claude asks to approve a plan in the terminal.";
/// The fixed last line of a card whose plan was cut.
pub const CUT_LINE: &str = "(plan cut)";
/// The fixed line after an `Approve plan` tap.
pub const APPROVED_LINE: &str = "Plan approved.";
/// The fixed line after a `Tell Claude what to change` tap.
pub const CHANGE_LINE: &str = "Send your changes as the next message.";
/// The label of the first button.
pub const APPROVE_LABEL: &str = "Approve plan";
/// The label of the second button.
pub const CHANGE_LABEL: &str = "Tell Claude what to change";
/// The callback index of the approve button. The keyboard and `approves` both use it.
pub const APPROVE_INDEX: u32 = 0;
/// The callback index of the change button.
pub const CHANGE_INDEX: u32 = 1;
/// The buttons in order: the label and the callback index.
pub const BUTTONS: [(&str, u32); 2] = [(APPROVE_LABEL, APPROVE_INDEX), (CHANGE_LABEL, CHANGE_INDEX)];
/// The most plan lines on a card.
pub const PLAN_LINES_MAX: usize = 80;
/// The most UTF-16 units of the whole card text. A character count is never above it.
pub const CARD_MAX: usize = 3499;
/// The most characters of the path line.
pub const PATH_MAX: usize = 300;
/// The most characters of the plan the daemon takes from the hook.
pub const PLAN_IN_MAX: usize = 20_000;
/// The most characters of the path the daemon takes from the hook.
pub const PATH_IN_MAX: usize = 500;

/// What a button index asks for: `Some(true)` approves, `Some(false)` keeps planning, `None` is no button.
#[must_use]
pub const fn approves(index: u32) -> Option<bool> {
    match index {
        APPROVE_INDEX => Some(true),
        CHANGE_INDEX => Some(false),
        _ => None,
    }
}

fn fold(line: &str) -> String {
    line.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn units(text: &str) -> usize {
    text.chars().fold(0usize, |all, c| all.saturating_add(c.len_utf16()))
}

fn take_units(line: &str, left: usize) -> String {
    let mut used = 0usize; // no-mut: the closure counts units
    line.chars()
        .take_while(|c| {
            used = used.saturating_add(c.len_utf16());
            used <= left
        })
        .collect()
}

/// The redacted plan lines that fit `room` units, and whether something was cut. Line breaks stay.
fn fit(text: &str, room: usize) -> (String, bool) {
    let mut body = String::new(); // no-mut: lines are appended
    let mut used = 0usize; // no-mut: the size grows
    let mut count = 0usize; // no-mut: the line count grows
    for raw in text.trim().lines() {
        let line = fold(raw);
        let sep = usize::from(count > 0);
        let need = units(&line).saturating_add(sep);
        if count >= PLAN_LINES_MAX {
            return (String::from(body.trim_end()), true);
        }
        if used.saturating_add(need) > room {
            if sep == 1 {
                body.push('\n');
            }
            body.push_str(&take_units(&line, room.saturating_sub(used).saturating_sub(sep)));
            return (String::from(body.trim_end()), true);
        }
        if sep == 1 {
            body.push('\n');
        }
        body.push_str(&line);
        used = used.saturating_add(need);
        count = count.saturating_add(1);
    }
    (body, false)
}

/// The card text: the fixed line, the path line when there is one, then the plan.
///
/// Redaction comes first. White space inside a line is folded and the line breaks stay. A cut never splits a
/// character and ends the card with [`CUT_LINE`].
#[must_use]
pub fn card_text(path: &str, plan: &str) -> Outgoing {
    let mut lines = alloc::vec![Outgoing::new(ASK_LINE)]; // no-mut: the other lines are pushed
    let shown: String = fold(Outgoing::new(path).as_str()).chars().take(PATH_MAX).collect();
    if !shown.is_empty() {
        lines.push(Outgoing::new(&shown));
    }
    let used = lines.iter().fold(0usize, |all, l| all.saturating_add(units(l.as_str())).saturating_add(1));
    let tail = units(CUT_LINE).saturating_add(1);
    let room = CARD_MAX.saturating_sub(used).saturating_sub(tail);
    let (body, cut) = fit(Outgoing::new(plan).as_str(), room);
    if !body.is_empty() {
        lines.push(Outgoing::new(&body));
    }
    if cut {
        lines.push(Outgoing::new(CUT_LINE));
    }
    Outgoing::lines(&lines)
}

/// The note text for a plan shown in the terminal. It has no plan and no path.
#[must_use]
pub fn note_text() -> Outgoing {
    Outgoing::new(NOTE_LINE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn key() -> String {
        ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat()
    }

    #[test]
    fn the_buttons_are_in_order_with_their_meaning() {
        assert_eq!(BUTTONS[0], ("Approve plan", APPROVE_INDEX));
        assert_eq!(BUTTONS[1], ("Tell Claude what to change", CHANGE_INDEX));
        assert_eq!(approves(BUTTONS[0].1), Some(true));
        assert_eq!(approves(BUTTONS[1].1), Some(false));
        assert_eq!(approves(2), None);
        assert_eq!(approves(u32::MAX), None);
    }

    #[test]
    fn line_breaks_stay_and_white_space_inside_a_line_folds() {
        let text = card_text("/p/a.md", "Step one\n  Step   two\n\nStep\tthree\n");
        assert_eq!(text.as_str(), "Claude asks to approve a plan:\n/p/a.md\nStep one\nStep two\n\nStep three");
        assert_eq!(card_text("", "Only").as_str(), "Claude asks to approve a plan:\nOnly");
        assert_eq!(note_text().as_str(), "Claude asks to approve a plan in the terminal.");
    }

    #[test]
    fn a_secret_never_shows_wherever_the_cut_falls() {
        for pad in [0, 100, 3000, 3400, 3440, 3460, 3480, 3490] {
            let plan = format!("{}\n{}", "a".repeat(pad), key());
            let text = card_text(&format!("/p/{}", key()), &plan);
            assert!(!text.as_str().contains("abcdefghij"), "{pad}");
            assert!(units(text.as_str()) <= CARD_MAX, "{pad}");
        }
        assert!(card_text("", &key()).as_str().contains("redacted"));
    }

    #[test]
    fn a_long_plan_is_cut_with_the_fixed_last_line() {
        let long = (0..200).map(|n| format!("line {n} {}", "x".repeat(90))).collect::<Vec<_>>().join("\n");
        let text = card_text("/p/a.md", &long);
        assert!(text.as_str().ends_with("\n(plan cut)"));
        assert!(units(text.as_str()) <= CARD_MAX);
        let many = (0..200).map(|n| format!("s{n}")).collect::<Vec<_>>().join("\n");
        let few = card_text("", &many);
        assert_eq!(few.as_str().lines().count(), PLAN_LINES_MAX + 2);
        assert!(few.as_str().ends_with("(plan cut)"));
        let wide = card_text("", &"\u{e9}".repeat(9000));
        assert!(wide.as_str().ends_with("\n(plan cut)") && units(wide.as_str()) <= CARD_MAX);
        let astral = card_text("", &"\u{1f600}".repeat(9000));
        assert!(units(astral.as_str()) <= CARD_MAX);
        assert!(!card_text("", "short").as_str().contains("(plan cut)"));
    }
}

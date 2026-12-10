//! The text of a question card (SPEC 26, 46). Every part is redacted first, shown on one line and then cut.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::outgoing::Outgoing;

/// The first line of the card.
pub const ASK_LINE: &str = "Claude asks:";
/// The first line of the note for a question that Claude shows in the terminal.
pub const NOTE_LINE: &str = "Claude asks a question in the terminal:";
/// The most characters of the question line.
pub const QUESTION_MAX: usize = 300;
/// The most characters of one option label in the card text.
pub const LABEL_MAX: usize = 60;
/// The most characters of one option description in the card text.
pub const DESCRIPTION_MAX: usize = 120;
/// The fewest options a card takes.
pub const OPTIONS_MIN: usize = 2;
/// The most options a card takes.
pub const OPTIONS_MAX: usize = 4;

/// Whether a question card takes these options: the count is in bounds and no label is blank.
#[must_use]
pub fn options_fit(options: &[(String, String)]) -> bool {
    (OPTIONS_MIN..=OPTIONS_MAX).contains(&options.len()) && options.iter().all(|(label, _)| !label.trim().is_empty())
}

/// One part on one line: redacted, white space folded to single spaces, then cut by character.
fn part(raw: &str, max: usize) -> Outgoing {
    let redacted = Outgoing::new(raw);
    let words: Vec<&str> = redacted.as_str().split_whitespace().collect();
    let line: String = words.join(" ").chars().take(max).collect();
    Outgoing::new(&line)
}

/// The line of one option: its number from one, the label and, when there is one, the description.
fn option_line(number: usize, label: &str, description: &str) -> Outgoing {
    let label = part(label, LABEL_MAX);
    let description = part(description, DESCRIPTION_MAX);
    if description.as_str().is_empty() {
        Outgoing::new(&format!("{number}. {}", label.as_str()))
    } else {
        Outgoing::new(&format!("{number}. {}: {}", label.as_str(), description.as_str()))
    }
}

/// The card text: the fixed line, the question, then one line per option as `(label, description)`.
#[must_use]
pub fn card_text(question: &str, options: &[(String, String)]) -> Outgoing {
    let mut lines = alloc::vec![Outgoing::new(ASK_LINE), part(question, QUESTION_MAX)]; // no-mut: lines are pushed
    for (i, (label, description)) in options.iter().enumerate() {
        lines.push(option_line(i.saturating_add(1), label, description));
    }
    Outgoing::lines(&lines)
}

/// The note text for a question shown in the terminal: the fixed line and the question only.
#[must_use]
pub fn note_text(question: &str) -> Outgoing {
    Outgoing::lines(&[Outgoing::new(NOTE_LINE), part(question, QUESTION_MAX)])
}

/// The fixed line after a tap. It names the option number only, never the label.
#[must_use]
pub fn answered_line(index: u32) -> String {
    format!("Answered: option {}.", index.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
    }

    #[test]
    fn the_card_has_the_question_and_one_line_per_option() {
        let text = card_text("Which\nway?", &opts(&[("A", "first"), ("B", ""), ("C", "third")]));
        assert_eq!(text.as_str(), "Claude asks:\nWhich way?\n1. A: first\n2. B\n3. C: third");
    }

    #[test]
    fn redaction_comes_before_the_cut() {
        let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        for pad in [0, 20, 40, 100, 110] {
            let text = format!("{} {key}", "a".repeat(pad));
            let card = card_text(&text, &opts(&[(&text, &text)]));
            assert!(!card.as_str().contains("abcdefghij"), "{pad}: {}", card.as_str());
            assert!(!note_text(&text).as_str().contains("abcdefghij"));
        }
        assert!(card_text("q", &opts(&[(&key, &key)])).as_str().contains("redacted"));
    }

    #[test]
    fn each_part_is_cut_on_a_character_boundary() {
        let long = "é".repeat(1000);
        let card = card_text(&long, &opts(&[(&long, &long)]));
        let lines: Vec<&str> = card.as_str().lines().collect();
        assert_eq!(lines[1].chars().count(), QUESTION_MAX);
        assert_eq!(lines[2].chars().count(), "1. ".len() + LABEL_MAX + ": ".len() + DESCRIPTION_MAX);
        assert_eq!(note_text(&long).as_str().lines().nth(1).unwrap().chars().count(), QUESTION_MAX);
    }

    #[test]
    fn the_fixed_line_names_the_number_only() {
        assert_eq!(answered_line(1), "Answered: option 2.");
        assert_eq!(note_text("Pick").as_str(), "Claude asks a question in the terminal:\nPick");
    }
}

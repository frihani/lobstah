//! Several questions in one `AskUserQuestion` call: which calls get cards, and the place line of a card.
//! The hook asks the questions one after the other. Each card is one ordinary question interaction.

use alloc::format;
use alloc::string::String;

use super::question::options_fit;

/// The most questions one call may hold for cards.
pub const QUESTIONS_MAX: usize = 4;

/// What the hook knows of one question.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    /// The question allows more than one answer, which a card cannot take.
    pub multi: bool,
    /// The options as `(label, description)`.
    pub options: &'a [(String, String)],
}

/// How the hook handles a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// No card: Claude asks in the terminal.
    None,
    /// One question, one card.
    Single,
    /// Two to four questions, one card after the other.
    Sequence,
}

/// The shape of a call. Any multi-select question or any options that do not fit gives `None` for the whole call.
#[must_use]
pub fn shape(questions: &[Facts<'_>]) -> Shape {
    if questions.is_empty() || questions.len() > QUESTIONS_MAX {
        return Shape::None;
    }
    if questions.iter().any(|q| q.multi || !options_fit(q.options)) {
        return Shape::None;
    }
    if questions.len() == 1 { Shape::Single } else { Shape::Sequence }
}

/// The text sent for question `index` (from one) of `total`. The first question keeps its own text.
#[must_use]
pub fn place_text(index: usize, total: usize, question: &str) -> String {
    if index <= 1 { String::from(question) } else { format!("Question {index} of {total}. {question}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    fn opts(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (format!("L{i}"), String::new())).collect()
    }

    fn run(list: &[(bool, usize)]) -> Shape {
        let held: Vec<Vec<(String, String)>> = list.iter().map(|(_, n)| opts(*n)).collect();
        let facts: Vec<Facts<'_>> = list.iter().zip(&held).map(|((m, _), o)| Facts { multi: *m, options: o }).collect();
        shape(&facts)
    }

    #[test]
    fn the_shape_follows_the_count_and_the_fit() {
        assert_eq!(run(&[]), Shape::None);
        assert_eq!(run(&[(false, 2)]), Shape::Single);
        for n in 2..=4 {
            assert_eq!(run(&vec![(false, 3); n]), Shape::Sequence);
        }
        assert_eq!(run(&[(false, 3); 5]), Shape::None);
        assert_eq!(run(&[(false, 2), (true, 2)]), Shape::None);
        assert_eq!(run(&[(false, 2), (false, 5)]), Shape::None);
        assert_eq!(run(&[(false, 1), (false, 2)]), Shape::None);
    }

    #[test]
    fn a_later_card_shows_its_place_and_the_first_does_not() {
        assert_eq!(place_text(1, 3, "Which?"), "Which?");
        assert_eq!(place_text(2, 3, "Which?"), "Question 2 of 3. Which?");
    }
}

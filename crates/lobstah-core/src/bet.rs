//! Predictions (PARITY C5): the domain names, the confidence rules and the scoring math. No IO.
//!
//! A bet is a claim with a confidence stated before the answer is known. The score is the Brier score,
//! taken across the whole life of each forecast so that an early revision pays.

use crate::search;
use alloc::string::String;
use alloc::vec::Vec;

/// A claim longer than this many characters is too vague to settle later.
pub const MAX_CLAIM_CHARS: usize = 500;

/// Fewer settled bets than this in total, and the numbers are noise.
pub const NOISE_BELOW: usize = 20;

/// The kind of judgment. Each one is scored apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Architecture,
    Effort,
    Risk,
}

impl Domain {
    /// The domains in the order the help text shows them.
    pub const ALL: [Self; 3] = [Self::Architecture, Self::Effort, Self::Risk];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Architecture => "architecture",
            Self::Effort => "effort",
            Self::Risk => "risk",
        }
    }

    /// Reads a name, ignoring case and outer space.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_lowercase();
        Self::ALL.into_iter().find(|d| d.as_str() == lower)
    }
}

/// The words joined by single spaces. This is how a claim, a rule, a note and a reason are stored.
#[must_use]
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A typed percent as a probability. A value above 1 is divided by 100, so `70` and `0.7` are the same.
#[must_use]
pub fn probability(typed: f64) -> f64 {
    if typed > 1.0 { typed / 100.0 } else { typed }
}

/// True when the confidence sits strictly between 0 and 1.
#[must_use]
pub fn valid_confidence(confidence: f64) -> bool {
    confidence > 0.0 && confidence < 1.0
}

/// The confidence as a whole percent, rounded half up (`int(c*100+0.5)`).
#[must_use]
pub fn percent(confidence: f64) -> u32 {
    let scaled = confidence * 100.0 + 0.5;
    (0..=100_u32).find(|p| f64::from(*p) + 1.0 > scaled).unwrap_or(100)
}

/// Whole seconds as a float. Epoch seconds are split in two so no cast is needed.
fn as_float(whole: i64) -> f64 {
    let part = |n: i64| f64::from(i32::try_from(n).unwrap_or(0));
    part(whole.div_euclid(1_000_000)) * 1_000_000.0 + part(whole.rem_euclid(1_000_000))
}

/// Seconds since the epoch of an RFC 3339 time, with any fraction kept. `None` when the text is not a time.
#[must_use]
pub fn seconds(stamp: &str) -> Option<f64> {
    let whole = search::epoch_secs(stamp)?;
    let fraction = stamp.get(19..).and_then(|rest| rest.strip_prefix('.')).map_or(0.0, |digits| {
        let kept: String = digits.chars().take_while(char::is_ascii_digit).collect();
        let scale = kept.chars().fold(1.0_f64, |s, _| s * 10.0);
        kept.parse::<f64>().map_or(0.0, |n| n / scale)
    });
    Some(as_float(whole) + fraction)
}

/// One stated confidence and the second it was stated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Forecast {
    pub confidence: f64,
    pub at: f64,
}

/// The score of one forecast path, each stated value weighted by how long it stood.
///
/// No forecast scores 0. One forecast is the plain squared error. A forecast whose span is not positive is
/// skipped, because the later one replaces it. If no span counts, the last value decides.
#[must_use]
pub fn time_weighted_brier(forecasts: &[Forecast], resolved_at: f64, outcome: f64) -> f64 {
    let square = |c: f64| (c - outcome) * (c - outcome);
    let (Some(first), Some(last)) = (forecasts.first(), forecasts.last()) else { return 0.0 };
    if forecasts.len() == 1 {
        return square(first.confidence);
    }
    let ends = forecasts.iter().skip(1).map(|f| f.at).chain([resolved_at]);
    let (weighted, total) = forecasts.iter().zip(ends).fold((0.0, 0.0), |(w, t), (f, end)| {
        let span = end - f.at;
        if span <= 0.0 { (w, t) } else { (w + square(f.confidence) * span, t + span) }
    });
    if total == 0.0 { square(last.confidence) } else { weighted / total }
}

/// What the score needs of one bet.
#[derive(Clone, Debug, PartialEq)]
pub struct Scored {
    pub domain: Domain,
    /// The confidence standing now.
    pub confidence: f64,
    /// `None` while open, else whether the claim held.
    pub held: Option<bool>,
    pub opened_at: f64,
    pub resolved_at: Option<f64>,
    /// The path, oldest first.
    pub forecasts: Vec<Forecast>,
}

/// The score of one domain.
#[derive(Clone, Debug, PartialEq)]
pub struct Calibration {
    pub domain: Domain,
    pub resolved: usize,
    pub open: usize,
    pub revised: usize,
    pub correct: usize,
    pub brier: f64,
    pub final_brier: f64,
    pub mean_confidence: f64,
    pub accuracy: f64,
}

#[derive(Default, Clone, Copy)]
struct Sums {
    resolved: usize,
    open: usize,
    revised: usize,
    correct: usize,
    brier: f64,
    last: f64,
    confidence: f64,
}

fn add(sums: Sums, bet: &Scored) -> Sums {
    let Some(held) = bet.held else { return Sums { open: sums.open + 1, ..sums } };
    let outcome = if held { 1.0 } else { 0.0 };
    let resolved_at = bet.resolved_at.unwrap_or(bet.opened_at);
    let miss = bet.confidence - outcome;
    Sums {
        resolved: sums.resolved + 1,
        revised: sums.revised + usize::from(bet.forecasts.len() > 1),
        correct: sums.correct + usize::from((bet.confidence > 0.5) == held),
        brier: sums.brier + time_weighted_brier(&bet.forecasts, resolved_at, outcome),
        last: sums.last + miss * miss,
        confidence: sums.confidence + bet.confidence,
        ..sums
    }
}

/// The score of each domain that has a settled or an open bet, in the order of [`Domain::ALL`].
/// Withdrawn bets are not passed in.
#[must_use]
pub fn calibrations(bets: &[Scored]) -> Vec<Calibration> {
    Domain::ALL
        .into_iter()
        .filter_map(|domain| {
            let s = bets.iter().filter(|b| b.domain == domain).fold(Sums::default(), add);
            if s.resolved == 0 && s.open == 0 {
                return None;
            }
            let n = f64::from(u32::try_from(s.resolved).unwrap_or(u32::MAX));
            let mean = |sum: f64| if s.resolved == 0 { 0.0 } else { sum / n };
            Some(Calibration {
                domain,
                resolved: s.resolved,
                open: s.open,
                revised: s.revised,
                correct: s.correct,
                brier: mean(s.brier),
                final_brier: mean(s.last),
                mean_confidence: mean(s.confidence),
                accuracy: mean(f64::from(u32::try_from(s.correct).unwrap_or(u32::MAX))),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "bet_tests.rs"]
mod tests;

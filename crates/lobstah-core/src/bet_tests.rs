//! Scoring tests. The numbers are the ones of the Go tests in `internal/db/bets_test.go`.

use super::*;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn plain(domain: Domain, confidence: f64, held: Option<bool>) -> Scored {
    let at = 1_000.0;
    Scored {
        domain,
        confidence,
        held,
        opened_at: at,
        resolved_at: held.map(|_| at),
        forecasts: alloc::vec![Forecast { confidence, at }],
    }
}

fn one(list: &[Scored], domain: Domain) -> Calibration {
    calibrations(list).into_iter().find(|c| c.domain == domain).unwrap()
}

/// Go `TestCalibrationScoresBrier`: risk calls 0.9 held and 0.8 missed, plus one open architecture call.
#[test]
fn test_calibration_scores_brier() {
    let list = [
        plain(Domain::Risk, 0.9, Some(true)),
        plain(Domain::Risk, 0.8, Some(false)),
        plain(Domain::Architecture, 0.6, None),
    ];
    let risk = one(&list, Domain::Risk);
    assert_eq!((risk.resolved, risk.correct), (2, 1));
    assert!(near(risk.brier, 0.325), "{}", risk.brier);
    assert!(near(risk.mean_confidence, 0.85));
    assert!(near(risk.accuracy, 0.5));
    let arch = one(&list, Domain::Architecture);
    assert_eq!((arch.open, arch.resolved), (1, 0));
    assert!(near(arch.brier, 0.0), "an unresolved domain is not scored");
    assert_eq!(calibrations(&list).len(), 2, "effort has nothing and is dropped");
}

/// Go `TestBrierEnds`.
#[test]
fn test_brier_ends() {
    for (conf, held, want) in [(0.99, true, 0.0001), (0.99, false, 0.9801), (0.5, true, 0.25)] {
        let got = one(&[plain(Domain::Effort, conf, Some(held))], Domain::Effort);
        assert!(near(got.brier, want), "{conf} {held}: {}", got.brier);
    }
}

/// Go `TestTimeWeightedBrierRewardsUpdatingEarly`: 0.3 on day 0, then 0.9, settled on day 30 as held.
fn moved_on(day: f64) -> Calibration {
    let d = 86_400.0;
    let path = alloc::vec![Forecast { confidence: 0.3, at: 0.0 }, Forecast { confidence: 0.9, at: day * d }];
    let bet = Scored {
        domain: Domain::Risk,
        confidence: 0.9,
        held: Some(true),
        opened_at: 0.0,
        resolved_at: Some(30.0 * d),
        forecasts: path,
    };
    one(&[bet], Domain::Risk)
}

#[test]
fn test_time_weighted_brier_rewards_updating_early() {
    let (early, late) = (moved_on(2.0), moved_on(28.0));
    assert!(near(early.brier, (0.49 * 2.0 + 0.01 * 28.0) / 30.0), "{}", early.brier);
    assert!(near(late.brier, (0.49 * 28.0 + 0.01 * 2.0) / 30.0), "{}", late.brier);
    assert!(early.brier < late.brier);
    assert!(near(early.final_brier, late.final_brier), "the final value cannot tell them apart");
    assert_eq!((early.revised, late.revised), (1, 1));
}

/// Go `TestUnrevisedBetScoresAsPlainSquaredError`.
#[test]
fn test_unrevised_bet_scores_as_plain_squared_error() {
    let mut bet = plain(Domain::Effort, 0.8, Some(false)); // no-mut: set below
    bet.resolved_at = Some(1_000.0 + 5.0 * 86_400.0);
    let got = one(&[bet], Domain::Effort);
    assert!(near(got.brier, 0.64) && near(got.final_brier, 0.64), "{got:?}");
    assert_eq!(got.revised, 0);
}

/// The fixture of three settled bets of acceptance 8, worked by hand.
#[test]
fn three_settled_bets_give_exact_brier_final_said_and_actual() {
    let list = [
        plain(Domain::Risk, 0.9, Some(true)),
        plain(Domain::Risk, 0.7, Some(false)),
        plain(Domain::Risk, 0.6, Some(true)),
    ];
    let risk = one(&list, Domain::Risk);
    // (0.01 + 0.49 + 0.16) / 3
    assert!(near(risk.brier, 0.22) && near(risk.final_brier, 0.22));
    assert!(near(risk.mean_confidence, 0.7333333333333333));
    assert!(near(risk.accuracy, 2.0 / 3.0));
}

#[test]
fn equal_instants_give_the_earlier_forecast_no_weight_and_fall_back_to_the_last() {
    let same = alloc::vec![Forecast { confidence: 0.2, at: 5.0 }, Forecast { confidence: 0.9, at: 5.0 }];
    assert!(near(time_weighted_brier(&same, 5.0, 1.0), 0.01), "no span at all: the last value");
    assert!(near(time_weighted_brier(&[], 5.0, 1.0), 0.0));
}

#[test]
fn a_percent_above_one_is_divided_and_the_rest_is_kept() {
    assert!(near(probability(70.0), 0.7) && near(probability(0.7), 0.7));
    assert!(near(probability(1.0), 1.0) && near(probability(0.0), 0.0));
    assert!(!valid_confidence(1.0) && !valid_confidence(0.0) && !valid_confidence(-0.5) && valid_confidence(0.01));
    assert_eq!((percent(0.7), percent(0.655), percent(0.994), percent(0.005)), (70, 66, 99, 1));
}

#[test]
fn a_time_keeps_its_fraction_and_a_claim_collapses_its_space() {
    assert!(near(seconds("1970-01-01T00:00:10.5Z").unwrap(), 10.5));
    assert!(near(seconds("2026-09-08T00:00:00Z").unwrap(), 1_788_825_600.0));
    assert!(seconds("nope").is_none());
    assert_eq!(collapse("  a \n b\t c "), "a b c");
    assert_eq!(Domain::parse(" Risk "), Some(Domain::Risk));
    assert_eq!(Domain::parse("vibes"), None);
}

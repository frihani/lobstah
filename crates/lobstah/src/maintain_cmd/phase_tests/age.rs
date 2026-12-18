use clap::Parser;

use crate::maintain_cmd::MaintainCli;
use crate::maintain_cmd::age::{DEFAULT_STALE_SECS, go_duration, human_age, parse_stale_after};

const DAY: i64 = 86_400;

#[derive(Parser)]
struct Probe {
    #[command(flatten)]
    maintain: MaintainCli,
}

fn stale_flag(args: &[&str]) -> Option<String> {
    let argv = std::iter::once("probe").chain(args.iter().copied());
    Probe::try_parse_from(argv).unwrap().maintain.stale_after
}

#[test]
fn stale_after_takes_days_with_a_space_or_an_equals_sign_and_a_duration() {
    assert_eq!(stale_flag(&["--stale-after", "7"]).as_deref(), Some("7"));
    assert_eq!(stale_flag(&["--stale-after=7"]).as_deref(), Some("7"));
    assert_eq!(stale_flag(&[]), None);
    assert_eq!(parse_stale_after("7"), Ok(7 * DAY));
    assert_eq!(parse_stale_after("168h"), Ok(7 * DAY));
    assert_eq!(parse_stale_after("1h30m"), Ok(5400));
    assert_eq!(parse_stale_after("1.5h"), Ok(5400));
    assert_eq!(parse_stale_after("+3"), Ok(3 * DAY));
    assert_eq!(DEFAULT_STALE_SECS, 21 * DAY);
}

#[test]
fn stale_after_refuses_zero_a_short_duration_and_text_with_the_exact_messages() {
    assert_eq!(parse_stale_after("0").unwrap_err(), "maintain: --stale-after must be at least one day");
    assert_eq!(parse_stale_after("-4").unwrap_err(), "maintain: --stale-after must be at least one day");
    assert_eq!(parse_stale_after("30m").unwrap_err(), "maintain: --stale-after 30m0s is too short to be useful");
    assert_eq!(parse_stale_after("59m59s").unwrap_err(), "maintain: --stale-after 59m59s is too short to be useful");
    assert_eq!(
        parse_stale_after("abc").unwrap_err(),
        "maintain: --stale-after \"abc\" is not a number of days or a duration"
    );
    for bad in ["", "h", "1x", "1h30", "--", "99999999999999999999"] {
        assert!(parse_stale_after(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn ages_read_as_weeks_days_hours_minutes_and_less_than_a_minute() {
    let cases = [
        (21 * DAY, "3 weeks"),
        (14 * DAY, "2 weeks"),
        (13 * DAY, "13 days"),
        (DAY, "1 day"),
        (23 * 3600, "23 hours"),
        (3600, "1 hour"),
        (120, "2 minutes"),
        (60, "1 minute"),
        (59, "less than a minute"),
        (-5, "less than a minute"),
    ];
    for (secs, want) in cases {
        assert_eq!(human_age(secs), want, "{secs}");
    }
}

#[test]
fn durations_print_as_go_does() {
    let cases = [
        (0, "0s"),
        (7, "7ms"),
        (1000, "1s"),
        (1500, "1.5s"),
        (1_800_000, "30m0s"),
        (7_200_000, "2h0m0s"),
        (-5_400_000, "-1h30m0s"),
    ];
    for (ms, want) in cases {
        assert_eq!(go_duration(ms), want, "{ms}");
    }
}

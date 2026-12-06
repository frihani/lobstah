use super::*;

fn ts(text: &str) -> i64 {
    parse_due(text).unwrap()
}

fn rule(text: &str) -> Rule {
    parse(text).unwrap()
}

#[test]
fn good_rules_parse_with_leading_zeros_and_any_weekday_case() {
    assert_eq!(rule("daily:07:00"), Rule::Daily { hour: 7, minute: 0 });
    assert_eq!(rule("daily:00:00"), Rule::Daily { hour: 0, minute: 0 });
    assert_eq!(rule("weekly:Tue:23:59"), Rule::Weekly { dow: 1, hour: 23, minute: 59 });
    assert_eq!(rule("weekly:mon:9:5"), Rule::Weekly { dow: 0, hour: 9, minute: 5 });
    assert_eq!(rule("monthly:31:12:00"), Rule::Monthly { day: 31, hour: 12, minute: 0 });
    assert_eq!(rule("hourly:9-17"), Rule::Hourly { from: 9, to: 17 });
    assert_eq!(rule("hourly:5-5"), Rule::Hourly { from: 5, to: 5 });
}

#[test]
fn bad_rules_give_the_spec_messages() {
    let cases = [
        ("", "recur \"\": unknown kind \"\" (want daily, weekly, monthly, or hourly)"),
        ("Daily:07:00", "recur \"Daily:07:00\": unknown kind \"Daily\" (want daily, weekly, monthly, or hourly)"),
        ("daily", "recur \"daily\": \"\" is not HH:MM"),
        ("daily:0700", "recur \"daily:0700\": \"0700\" is not HH:MM"),
        ("daily:24:00", "recur \"daily:24:00\": \"24\" is not an hour 0-23"),
        ("daily:+7:00", "recur \"daily:+7:00\": \"+7\" is not an hour 0-23"),
        ("daily:-0:00", "recur \"daily:-0:00\": \"-0\" is not an hour 0-23"),
        ("daily:07:60", "recur \"daily:07:60\": \"60\" is not a minute 0-59"),
        ("daily:99:99", "recur \"daily:99:99\": \"99\" is not an hour 0-23"),
        (
            "daily:99999999999999999999:00",
            "recur \"daily:99999999999999999999:00\": \"99999999999999999999\" is not an hour 0-23",
        ),
        ("weekly:mon", "recur \"weekly:mon\": want weekly:DOW:HH:MM"),
        (
            "weekly:monday:09:00",
            "recur \"weekly:monday:09:00\": \"monday\" is not a weekday (mon/tue/wed/thu/fri/sat/sun)",
        ),
        ("weekly:xx:99:00", "recur \"weekly:xx:99:00\": \"xx\" is not a weekday (mon/tue/wed/thu/fri/sat/sun)"),
        ("monthly:1", "recur \"monthly:1\": want monthly:DD:HH:MM"),
        ("monthly:0:09:00", "recur \"monthly:0:09:00\": \"0\" is not a day of month 1-31"),
        ("monthly:32:09:00", "recur \"monthly:32:09:00\": \"32\" is not a day of month 1-31"),
        ("monthly:99:99:99", "recur \"monthly:99:99:99\": \"99\" is not a day of month 1-31"),
        ("hourly:9", "recur \"hourly:9\": \"9\" is not H1-H2"),
        ("hourly:9-24", "recur \"hourly:9-24\": \"24\" is not an hour 0-23"),
        ("hourly:-1-5", "recur \"hourly:-1-5\": \"\" is not an hour 0-23"),
        ("hourly:18-9", "recur \"hourly:18-9\": hourly range \"18-9\" must not wrap past midnight"),
    ];
    for (text, want) in cases {
        assert_eq!(parse(text), Err(want.into()), "{text}");
    }
}

#[test]
fn daily_is_strictly_after() {
    let r = rule("daily:09:30");
    assert_eq!(next_after(&r, ts("2026-12-06 09:29")), ts("2026-12-06 09:30"));
    assert_eq!(next_after(&r, ts("2026-12-06 09:30")), ts("2026-12-07 09:30"));
    assert_eq!(next_after(&r, ts("2026-12-31 10:00")), ts("2027-01-01 09:30"));
}

#[test]
fn weekly_finds_the_next_weekday() {
    let r = rule("weekly:fri:08:00");
    // 2026-12-06 is a Sunday.
    assert_eq!(next_after(&r, ts("2026-12-06 12:00")), ts("2026-12-11 08:00"));
    assert_eq!(next_after(&r, ts("2026-12-11 07:59")), ts("2026-12-11 08:00"));
    assert_eq!(next_after(&r, ts("2026-12-11 08:00")), ts("2026-12-18 08:00"));
    assert_eq!(next_after(&rule("weekly:sun:00:00"), ts("2026-12-06 00:00")), ts("2026-12-13 00:00"));
    assert_eq!(next_after(&rule("weekly:mon:00:00"), ts("2026-12-06 00:00")), ts("2026-12-07 00:00"));
}

#[test]
fn monthly_clamps_to_the_month_end() {
    let r = rule("monthly:31:10:00");
    assert_eq!(next_after(&r, ts("2026-01-31 10:00")), ts("2026-02-28 10:00"));
    assert_eq!(next_after(&r, ts("2026-02-28 10:00")), ts("2026-03-31 10:00"));
    assert_eq!(next_after(&r, ts("2028-01-31 10:00")), ts("2028-02-29 10:00"));
    assert_eq!(next_after(&r, ts("2026-04-01 00:00")), ts("2026-04-30 10:00"));
    assert_eq!(next_after(&r, ts("2026-12-31 10:00")), ts("2027-01-31 10:00"));
    assert_eq!(next_after(&rule("monthly:15:10:00"), ts("2026-12-15 09:00")), ts("2026-12-15 10:00"));
    assert_eq!(next_after(&rule("monthly:29:00:00"), ts("2100-01-30 00:00")), ts("2100-02-28 00:00"));
}

#[test]
fn hourly_moves_into_the_window() {
    let r = rule("hourly:9-17");
    assert_eq!(next_after(&r, ts("2026-12-06 05:20")), ts("2026-12-06 09:00"));
    assert_eq!(next_after(&r, ts("2026-12-06 08:00")), ts("2026-12-06 09:00"));
    assert_eq!(next_after(&r, ts("2026-12-06 09:00")), ts("2026-12-06 10:00"));
    assert_eq!(next_after(&r, ts("2026-12-06 12:59")), ts("2026-12-06 13:00"));
    assert_eq!(next_after(&r, ts("2026-12-06 16:30")), ts("2026-12-06 17:00"));
    assert_eq!(next_after(&r, ts("2026-12-06 17:00")), ts("2026-12-07 09:00"));
    assert_eq!(next_after(&rule("hourly:0-23"), ts("2026-12-31 23:10")), ts("2027-01-01 00:00"));
    assert_eq!(next_after(&rule("hourly:0-0"), ts("2026-12-06 00:00")), ts("2026-12-07 00:00"));
}

#[test]
fn the_next_time_is_always_later() {
    for text in ["daily:00:00", "weekly:wed:12:00", "monthly:1:00:00", "hourly:3-4"] {
        let r = rule(text);
        for after in [0, 86_399, 951_782_400, 1_709_164_799, 1_767_225_600] {
            assert!(next_after(&r, after) > after, "{text} {after}");
        }
    }
}

#[test]
fn due_times_accept_three_layouts() {
    assert_eq!(ts("2026-12-01T15:04"), ts("2026-12-01 15:04"));
    assert_eq!(ts("2026-12-01"), ts("2026-12-01 00:00"));
    assert_eq!(ts("1970-01-01"), 0);
    assert_eq!(ts("2024-02-29 12:00") - ts("2024-02-28 12:00"), 86_400);
}

#[test]
fn due_times_refuse_other_text() {
    for text in [
        "",
        "tomorrow",
        "2026-12-01T15",
        "2026-12-01 15:04:05",
        "2026-13-01",
        "2025-02-29",
        "2026-12-01 24:00",
        "2026-12-01 12:60",
        "2026-12-1",
        "+026-12-01",
        "2026-12-01x15:04",
        "2026/12/01",
        "-026-12-01",
    ] {
        let e = parse_due(text).unwrap_err();
        assert!(e.starts_with(&alloc::format!("--at \"{text}\" is not a date")), "{text}: {e}");
    }
}

#[test]
fn a_past_time_still_parses() {
    assert!(ts("2001-01-01") < ts("2026-01-01"));
}

#[test]
fn minute_text_prints_utc() {
    assert_eq!(minute_text(ts("2026-12-01T15:04")), "2026-12-01 15:04");
    assert_eq!(minute_text(0), "1970-01-01 00:00");
}

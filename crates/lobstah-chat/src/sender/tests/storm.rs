//! A store that fails writes cannot make the loop create a surface or resend a message every second.

use super::fakes::*;

const FIVE_MINUTES_NAPS: usize = 1500;

#[test]
fn a_store_that_fails_every_save_gives_at_most_one_create_per_minute() {
    let s = Setup { fail_saves: true, naps: FIVE_MINUTES_NAPS, ..setup(vec![row(1, "A", 1, "x")]) };
    let r = drive(s);
    let at = r.times("open_surface");
    assert_eq!(at, [1000, 64000, 124000, 184000, 244000]);
    assert!(at.windows(2).all(|w| w[1] - w[0] >= 60_000), "{at:?}");
    assert!(r.sends().is_empty());
    assert!(r.logs.len() <= 12, "the waits grow: {} faults", r.logs.len());
    assert_eq!(r.queued(), 1);
}

#[test]
fn a_store_that_never_marks_a_row_sent_gets_resends_with_growing_waits() {
    let s = Setup {
        surfaces: vec![("A", 5)],
        mark_failures: u32::MAX,
        naps: FIVE_MINUTES_NAPS,
        ..setup(vec![row(1, "A", 1, "x")])
    };
    let r = drive(s);
    let gaps: Vec<i64> = r.times("send").windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(gaps[..8], [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000]);
    assert!(gaps.iter().all(|g| *g <= 60_000));
    assert!(r.sends().len() <= 10, "{}", r.sends().len());
}

#[test]
fn a_task_that_waits_for_its_surface_does_not_delay_another_task() {
    let s = Setup {
        surfaces: vec![("B", 7)],
        fail_saves: true,
        naps: 100,
        ..setup(vec![row(1, "A", 1, "a1"), row(2, "B", 2, "b1"), row(3, "B", 3, "b2")])
    };
    let r = drive(s);
    let sends = r.times("send");
    assert_eq!(sends.len(), 2, "{sends:?}");
    assert_eq!(sends[0], 2000);
    assert_eq!(sends[1], 2000, "B2 waited behind A: {sends:?}");
    let held = r.logs.iter().filter(|l| l.contains("a surface was made a moment ago")).count();
    assert!(held >= 2, "A is held in each round: {:?}", r.logs);
    assert_eq!(r.creates(), 1);
    assert_eq!(r.queued(), 1);
}

//! The star use case: any lifecycle, a repeat star takes the new time, unstar clears.

use super::*;

#[test]
fn star_and_unstar_work_in_every_lifecycle() {
    let (mem, _, app) = {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        app.create_task(&input("/w/a")).unwrap();
        (mem, tmux, app)
    };
    let before = row(&mem, 0).updated_at;
    for lifecycle in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
        mem.rows.lock().unwrap()[0].lifecycle = lifecycle;
        let got = app.set_starred("000001", true, "2031-01-01T00:00:00Z").unwrap();
        assert_eq!(got.updated_at, before);
        assert_eq!(got.lifecycle, lifecycle);
        assert_eq!(app.starred_at(&got).unwrap().as_deref(), Some("2031-01-01T00:00:00Z"));
        app.set_starred("000001", false, "2031-01-02T00:00:00Z").unwrap();
        assert_eq!(app.starred_at(&got).unwrap(), None, "{lifecycle:?}");
        assert_eq!(row(&mem, 0).updated_at, before, "{lifecycle:?}");
    }
}

#[test]
fn a_repeat_star_takes_the_new_time_as_go_does_and_unstar_is_idempotent() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/a")).unwrap();
    let task = row(&mem, 0);
    app.set_starred("000001", true, "2031-01-01T00:00:00Z").unwrap();
    app.set_starred("000001", true, "2031-01-03T00:00:00Z").unwrap();
    assert_eq!(app.starred_at(&task).unwrap().as_deref(), Some("2031-01-03T00:00:00Z"));
    app.set_starred("000001", false, "t").unwrap();
    app.set_starred("000001", false, "t").unwrap();
    assert_eq!(app.starred_at(&task).unwrap(), None);
}

#[test]
fn a_star_keeps_an_old_updated_at_so_the_stale_phase_still_sees_the_task_as_idle() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/a")).unwrap();
    "2020-01-01T00:00:00Z".clone_into(&mut mem.rows.lock().unwrap()[0].updated_at);
    app.set_starred("000001", true, "2031-01-01T00:00:00Z").unwrap();
    assert_eq!(row(&mem, 0).updated_at, "2020-01-01T00:00:00Z");
    app.set_starred("000001", false, "2031-01-02T00:00:00Z").unwrap();
    assert_eq!(row(&mem, 0).updated_at, "2020-01-01T00:00:00Z");
}

#[test]
fn an_unknown_selector_is_not_found() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    assert!(app.set_starred("nope", true, "t").is_err());
}

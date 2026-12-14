use super::*;
use crate::purge::{Prompted, eligible};

fn three() -> (Mem, FakeTmux, Tasks) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    for cwd in ["/w/a", "/w/b", "/w/c"] {
        app.create_task(&input(cwd)).unwrap();
    }
    (mem, tmux, app)
}

fn finish(mem: &Mem, index: usize, lifecycle: Lifecycle) {
    mem.rows.lock().unwrap()[index].lifecycle = lifecycle;
}

fn id(mem: &Mem, index: usize) -> String {
    row(mem, index).id.as_str().to_owned()
}

#[test]
fn the_rule_is_new_and_finished_and_unprompted_and_not_from_telegram() {
    let (mem, _, _) = three();
    let base = row(&mem, 0);
    let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
    let lifecycles = [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived];
    for lifecycle in lifecycles {
        for turn in turns {
            for prompted in [Prompted::No, Prompted::Yes] {
                let task = TaskRecord { lifecycle, turn, ..base.clone() };
                let want = lifecycle != Lifecycle::Open && turn == Turn::New && prompted == Prompted::No;
                assert_eq!(eligible(&task, prompted), want, "{lifecycle:?} {turn:?} {prompted:?}");
            }
        }
    }
    for origin in ["telegram", "Telegram"] {
        let task = TaskRecord { lifecycle: Lifecycle::Done, origin: origin.to_owned(), ..base.clone() };
        assert!(!eligible(&task, Prompted::No), "{origin}");
    }
    let done = TaskRecord { lifecycle: Lifecycle::Archived, origin: "desktop".to_owned(), ..base };
    assert!(eligible(&done, Prompted::No));
}

#[test]
fn candidates_are_listed_with_no_tmux_call_and_no_write() {
    let (mem, tmux, app) = three();
    finish(&mem, 0, Lifecycle::Done);
    finish(&mem, 1, Lifecycle::Archived);
    tmux.calls.lock().unwrap().clear();
    let before = mem.rows.lock().unwrap().clone();
    let found = app.purge_candidates().unwrap();
    assert_eq!(found.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(tmux.calls.lock().unwrap().is_empty());
    assert_eq!(*mem.rows.lock().unwrap(), before);
}

#[test]
fn a_stored_prompt_or_reply_keeps_the_task_out() {
    let (mem, _, app) = three();
    for i in 0..3 {
        finish(&mem, i, Lifecycle::Done);
    }
    mem.set_first_prompt(&row(&mem, 0).id, "text").unwrap();
    mem.add_reply(&row(&mem, 1).id, "reply", "2030-01-01T00:00:00Z", 3).unwrap();
    let found = app.purge_candidates().unwrap();
    assert_eq!(found.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["c"]);
}

#[test]
fn a_starred_task_is_never_listed_or_purged() {
    let (mem, _, app) = three();
    for i in 0..3 {
        finish(&mem, i, Lifecycle::Done);
    }
    let starred = id(&mem, 1);
    app.set_starred("b", true, "2031-01-01T00:00:00Z").unwrap();
    let found = app.purge_candidates().unwrap();
    assert_eq!(found.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["a", "c"]);
    let out = app.purge_tasks(std::slice::from_ref(&starred)).unwrap();
    assert_eq!((out.deleted.len(), out.skipped), (0, vec![starred]));
    app.set_starred("b", false, "2031-01-02T00:00:00Z").unwrap();
    assert_eq!(app.purge_candidates().unwrap().len(), 3);
}

#[test]
fn a_confirmed_call_deletes_only_the_ids_that_are_still_eligible() {
    let (mem, tmux, app) = three();
    finish(&mem, 0, Lifecycle::Done);
    finish(&mem, 1, Lifecycle::Done);
    let (a, b, c) = (id(&mem, 0), id(&mem, 1), id(&mem, 2));
    set_turn(&mem, 1, Turn::Working);
    let asked = [a.clone(), b.clone(), c.clone(), a[..6].to_owned(), "a".to_owned(), "nope".to_owned()];
    let out = app.purge_tasks(&asked).unwrap();
    assert_eq!(out.deleted.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [a.as_str()]);
    assert_eq!(out.skipped, [b, c, a[..6].to_owned(), "a".to_owned(), "nope".to_owned()]);
    assert!(out.failed.is_empty());
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
}

#[test]
fn an_empty_list_and_a_repeated_id_delete_nothing_more() {
    let (mem, tmux, app) = three();
    finish(&mem, 0, Lifecycle::Archived);
    tmux.calls.lock().unwrap().clear();
    assert_eq!(app.purge_tasks(&[]).unwrap(), Purged::default());
    assert!(tmux.calls.lock().unwrap().is_empty());
    let a = id(&mem, 0);
    let out = app.purge_tasks(&[a.clone(), a]).unwrap();
    assert_eq!((out.deleted.len(), out.skipped.len(), out.failed.len()), (1, 1, 0));
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
}

#[test]
fn a_failed_kill_of_a_live_session_keeps_that_task_and_goes_on() {
    let (mem, _, _) = three();
    finish(&mem, 0, Lifecycle::Done);
    finish(&mem, 1, Lifecycle::Done);
    let tmux = FakeTmux { kill_fails: true, existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    let ids = [id(&mem, 0), id(&mem, 1)];
    let out = app.purge_tasks(&ids).unwrap();
    assert_eq!(out.failed.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["a"]);
    assert_eq!(out.deleted.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["b"]);
    let left: Vec<String> = mem.rows.lock().unwrap().iter().map(|t| t.slug.clone()).collect();
    assert_eq!(left, ["a", "c"]);
}

#[test]
fn a_recorded_folder_path_keeps_a_new_done_task_out_even_when_the_folder_is_gone() {
    let (mem, _, app) = three();
    finish(&mem, 0, Lifecycle::Done);
    finish(&mem, 1, Lifecycle::Done);
    let (a, b) = (row(&mem, 0).id, id(&mem, 1));
    mem.set_task_path(&a, "/r/gone").unwrap();
    let found = app.purge_candidates().unwrap();
    assert_eq!(found.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["b"]);
    let out = app.purge_tasks(&[a.as_str().to_owned(), b.clone()]).unwrap();
    assert_eq!(out.skipped, [a.as_str().to_owned()]);
    assert_eq!(out.deleted.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [b.as_str()]);
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
}

#[test]
fn an_imported_new_done_or_archived_task_is_never_offered_or_deleted() {
    let (mem, _, app) = three();
    finish(&mem, 0, Lifecycle::Done);
    finish(&mem, 1, Lifecycle::Archived);
    finish(&mem, 2, Lifecycle::Done);
    mem.imported.lock().unwrap().extend([row(&mem, 0).id, row(&mem, 1).id]);
    let found = app.purge_candidates().unwrap();
    assert_eq!(found.iter().map(|t| t.slug.as_str()).collect::<Vec<_>>(), ["c"]);
    let asked = [id(&mem, 0), id(&mem, 1)];
    let out = app.purge_tasks(&asked).unwrap();
    assert!(out.deleted.is_empty() && out.failed.is_empty());
    assert_eq!(out.skipped, asked);
    assert_eq!(mem.rows.lock().unwrap().len(), 3);
}

#[test]
fn a_read_error_on_the_imported_check_makes_the_task_not_eligible() {
    let (mem, _, app) = three();
    finish(&mem, 0, Lifecycle::Done);
    mem.fail_is_imported.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(app.purge_candidates().unwrap().is_empty());
    let out = app.purge_tasks(&[id(&mem, 0)]).unwrap();
    assert_eq!((out.deleted.len(), out.skipped.len(), out.failed.len()), (0, 1, 0));
    assert_eq!(mem.rows.lock().unwrap().len(), 3);
}

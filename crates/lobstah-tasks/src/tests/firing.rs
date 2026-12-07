use super::input::{hook, id, pasted, ready, working};
use super::*;
use crate::FIRE_BATCH_MAX;
use lobstah_core::reminder::{self, WRAPPER};

const NOW: &str = "2030-01-02T03:04:05Z";
const PAST: &str = "2001-01-01T00:00:00Z";

pub(super) fn remind(app: &Tasks, mem: &Mem, text: &str, due: &str, recur: &str, keep_open: bool) -> ReminderItem {
    let new = NewReminder { selector: &id(mem), prompt: text, due_at: due, recur, keep_open };
    app.create_reminder(&new).unwrap()
}

fn edit(mem: &Mem, f: impl FnOnce(&mut TaskRecord)) {
    f(&mut mem.rows.lock().unwrap()[0]);
}

fn all(mem: &Mem) -> Vec<ReminderRow> {
    mem.reminders.list_reminders(true).unwrap()
}

fn queued(app: &Tasks, mem: &Mem) -> usize {
    app.pending_inputs(&row(mem, 0)).unwrap()
}

fn via(report: &FireReport) -> Vec<&str> {
    report.fired.iter().map(|i| i.row.fired_via.as_str()).collect()
}

fn wrapped(text: &str) -> String {
    reminder::wrap(text)
}

#[test]
fn route_six_injects_into_an_idle_live_task_and_sets_the_flag() {
    let (mem, tmux, app) = ready();
    remind(&app, &mem, "check", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(via(&report), ["inject"]);
    assert_eq!(pasted(&tmux, &mem), [wrapped("check")]);
    assert_eq!((row(&mem, 0).turn, queued(&app, &mem)), (Turn::Working, 0));
    let stored = &all(&mem)[0];
    assert_eq!((stored.fired_at.as_str(), stored.fired_via.as_str()), (NOW, "inject"));
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(true));
}

#[test]
fn keep_open_clears_the_flag() {
    let (mem, _tmux, app) = ready();
    mem.reminders.set_stop_when_idle(&row(&mem, 0).id, true).unwrap();
    remind(&app, &mem, "x", PAST, "", true);
    app.fire_due(NOW, false).unwrap();
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(false));
}

#[test]
fn route_four_queues_for_working_question_and_permission_and_stop_delivers() {
    for turn in [Turn::Working, Turn::Question, Turn::Permission] {
        let (mem, tmux, app) = ready();
        working(&app, &mem);
        edit(&mem, |t| t.turn = turn);
        remind(&app, &mem, "later", PAST, "", false);
        let report = app.fire_due(NOW, false).unwrap();
        assert_eq!(via(&report), ["queue"]);
        assert_eq!((pasted(&tmux, &mem).len(), queued(&app, &mem)), (0, 1));
    }
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    remind(&app, &mem, "later", PAST, "", false);
    app.fire_due(NOW, false).unwrap();
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), [wrapped("later")]);
}

#[test]
fn route_three_reports_a_failed_turn_and_leaves_the_reminder_pending() {
    let (mem, tmux, app) = ready();
    edit(&mem, |t| t.turn = Turn::Error);
    remind(&app, &mem, "x", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!((report.fired.len(), report.turn_failed.len(), report.needs_recover.len()), (0, 1, 0));
    assert_eq!((all(&mem)[0].fired_at.as_str(), queued(&app, &mem), pasted(&tmux, &mem).len()), ("", 0, 0));
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(false));
}

#[test]
fn route_two_reports_recovery_and_writes_nothing_to_the_task() {
    let (mem, tmux, app) = ready();
    edit(&mem, |t| t.recovery = Recovery::InterruptedWork);
    let before = row(&mem, 0);
    remind(&app, &mem, "x", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!((report.fired.len(), report.needs_recover.len()), (0, 1));
    assert_eq!(row(&mem, 0), before);
    assert_eq!((all(&mem)[0].fired_at.as_str(), queued(&app, &mem)), ("", 0));
    assert!(tmux.created.lock().unwrap().len() == 2 && pasted(&tmux, &mem).is_empty());
}

#[test]
fn route_five_resumes_a_stopped_task_and_the_session_start_pastes_once() {
    let (mem, tmux, app) = ready();
    edit(&mem, |t| t.runtime = Runtime::None);
    remind(&app, &mem, "wake", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(via(&report), ["resume_then_inject"]);
    assert_eq!((tmux.created.lock().unwrap().len(), queued(&app, &mem), pasted(&tmux, &mem).len()), (3, 1, 0));
    assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
    hook(&app, &mem, "SessionStart", None);
    assert_eq!(pasted(&tmux, &mem), [wrapped("wake")]);
    hook(&app, &mem, "SessionStart", None);
    hook(&app, &mem, "Stop", None);
    assert_eq!((pasted(&tmux, &mem).len(), queued(&app, &mem), row(&mem, 0).turn), (1, 0, Turn::Waiting));
}

#[test]
fn route_five_marks_fired_even_when_the_resume_fails() {
    let (mem, _tmux, app) = ready();
    edit(&mem, |t| t.runtime = Runtime::None);
    let broken = make(&mem, &FakeTmux { fail: true, ..FakeTmux::default() });
    remind(&broken, &mem, "wake", PAST, "", false);
    let report = broken.fire_due(NOW, false).unwrap();
    assert_eq!(via(&report), ["resume_then_inject"]);
    assert_eq!((all(&mem)[0].fired_via.as_str(), queued(&app, &mem)), ("resume_then_inject", 1));
    assert!(broken.fire_due(NOW, false).unwrap().fired.is_empty());
}

#[test]
fn route_one_reopens_a_done_task_then_resumes_it() {
    let (mem, tmux, app) = ready();
    edit(&mem, |t| {
        t.lifecycle = Lifecycle::Done;
        t.runtime = Runtime::None;
    });
    remind(&app, &mem, "again", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(via(&report), ["resume_then_inject"]);
    assert_eq!(
        (row(&mem, 0).lifecycle, tmux.created.lock().unwrap().len(), queued(&app, &mem)),
        (Lifecycle::Open, 3, 1)
    );
    hook(&app, &mem, "SessionStart", None);
    assert_eq!(pasted(&tmux, &mem), [wrapped("again")]);
}

#[test]
fn a_dry_run_classifies_and_writes_nothing() {
    let (mem, tmux, app) = ready();
    remind(&app, &mem, "a", PAST, "daily:09:00", false);
    let (task_before, rows_before) = (row(&mem, 0), all(&mem));
    let calls_before = tmux.calls.lock().unwrap().len();
    let report = app.fire_due(NOW, true).unwrap();
    assert_eq!(via(&report), ["inject"]);
    assert_eq!((row(&mem, 0), all(&mem)), (task_before, rows_before));
    assert_eq!((tmux.calls.lock().unwrap().len(), queued(&app, &mem)), (calls_before, 0));
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(false));
    edit(&mem, |t| t.lifecycle = Lifecycle::Done);
    assert_eq!(via(&app.fire_due(NOW, true).unwrap()), ["resume_then_inject"]);
    assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Done);
}

#[test]
fn the_fired_mark_is_conditional_and_two_calls_deliver_once() {
    let (mem, _tmux, app) = ready();
    let made = remind(&app, &mem, "once", PAST, "", false);
    assert_eq!(mem.reminders.mark_fired(&made.row.id, "queue", NOW), Ok(true));
    assert_eq!(mem.reminders.mark_fired(&made.row.id, "queue", NOW), Ok(false));
    let (mem, tmux, app) = ready();
    remind(&app, &mem, "once", PAST, "", false);
    assert_eq!(app.fire_due(NOW, false).unwrap().fired.len(), 1);
    assert!(app.fire_due(NOW, false).unwrap().fired.is_empty());
    assert_eq!(pasted(&tmux, &mem).len(), 1);
}

#[test]
fn a_failing_reminder_does_not_stop_the_batch() {
    let (mem, tmux, app) = ready();
    let bad = ReminderRow {
        prompt: "bad\u{1b}text".to_owned(),
        ..all_row(&remind(&app, &mem, "x", "2001-01-01T00:00:00Z", "", false))
    };
    mem.reminders.cancel_reminder(&bad.id, NOW).unwrap();
    mem.reminders.insert_reminder(&ReminderRow { id: "bad-1".to_owned(), cancelled_at: String::new(), ..bad }).unwrap();
    remind(&app, &mem, "good", "2002-01-01T00:00:00Z", "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(report.fired.len(), 1);
    assert_eq!(pasted(&tmux, &mem), [wrapped("good")]);
    assert!(all(&mem).iter().any(|r| r.id == "bad-1" && r.fired_at.is_empty()));
}

fn all_row(item: &ReminderItem) -> ReminderRow {
    item.row.clone()
}

#[test]
fn a_repeat_is_due_after_its_own_due_time_unfired_in_the_same_call_and_wrapped_once() {
    let (mem, _tmux, app) = ready();
    remind(&app, &mem, "daily", "2029-12-01T09:00:00Z", "daily:09:00", true);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(report.fired.len(), 1);
    let rows = all(&mem);
    let next = rows.iter().find(|r| r.fired_at.is_empty()).unwrap();
    assert_eq!(
        (next.due_at.as_str(), next.recur.as_str(), next.keep_open),
        ("2029-12-02T09:00:00Z", "daily:09:00", true)
    );
    assert_eq!(next.prompt.matches(WRAPPER).count(), 1);
    assert_eq!(reminder::strip(&next.prompt), "daily");
    assert_eq!(rows.iter().filter(|r| r.fired_at.is_empty()).count(), 1);
}

#[test]
fn a_bad_stored_rule_keeps_the_fired_mark() {
    let (mem, _tmux, app) = ready();
    remind(&app, &mem, "x", PAST, "", false);
    let mut stored = all(&mem)[0].clone(); // no-mut: set below
    mem.reminders.cancel_reminder(&stored.id, NOW).unwrap();
    stored.id = "r-bad".to_owned();
    stored.cancelled_at = String::new();
    stored.recur = "nonsense".to_owned();
    mem.reminders.insert_reminder(&stored).unwrap();
    assert_eq!(app.fire_due(NOW, false).unwrap().fired.len(), 1);
    assert_eq!(all(&mem).iter().filter(|r| r.fired_at.is_empty()).count(), 0);
}

#[test]
fn one_call_handles_at_most_the_batch_bound() {
    let (mem, _tmux, app) = ready();
    edit(&mem, |t| t.recovery = Recovery::InterruptedWork);
    let first = remind(&app, &mem, "x", PAST, "", false);
    for n in 0..FIRE_BATCH_MAX + 5 {
        mem.reminders.insert_reminder(&ReminderRow { id: format!("r-{n}"), ..all_row(&first) }).unwrap();
    }
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(report.needs_recover.len(), FIRE_BATCH_MAX);
}

#[test]
fn a_not_yet_due_reminder_stays_pending_and_a_full_queue_leaves_it_pending() {
    let (mem, tmux, app) = ready();
    remind(&app, &mem, "soon", "2031-01-01T00:00:00Z", "", false);
    assert!(app.fire_due(NOW, false).unwrap().fired.is_empty());
    working(&app, &mem);
    for _ in 0..100 {
        app.send_input(&id(&mem), "q", "desktop").unwrap();
    }
    remind(&app, &mem, "now", PAST, "", false);
    assert!(app.fire_due(NOW, false).unwrap().fired.is_empty());
    assert!(all(&mem).iter().all(|r| r.fired_at.is_empty()));
    assert!(pasted(&tmux, &mem).is_empty());
}

#[test]
fn a_typed_prompt_clears_the_flag_and_a_reminder_prompt_keeps_it() {
    let (mem, _tmux, app) = ready();
    remind(&app, &mem, "go", PAST, "", false);
    app.fire_due(NOW, false).unwrap();
    hook(&app, &mem, "UserPromptSubmit", Some(&wrapped("go")));
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(true));
    hook(&app, &mem, "Stop", None);
    hook(&app, &mem, "UserPromptSubmit", Some("typed by a person"));
    assert_eq!(mem.reminders.stop_when_idle(&row(&mem, 0).id), Ok(false));
}

fn cancel_all(r: &MemoryReminders) {
    for row in r.list_reminders(true).unwrap() {
        r.cancel_reminder(&row.id, NOW).unwrap();
    }
}

fn fire_all(r: &MemoryReminders) {
    for row in r.list_reminders(true).unwrap() {
        r.mark_fired(&row.id, "queue", NOW).unwrap();
    }
}

#[test]
fn a_reminder_gone_after_the_list_read_writes_nothing() {
    let hooks: [fn(&MemoryReminders); 2] = [cancel_all, fire_all];
    for hook in hooks {
        for stopped in [false, true] {
            let (mem, tmux, app) = ready();
            edit(&mem, |t| {
                t.lifecycle = Lifecycle::Done;
                t.runtime = Runtime::None;
            });
            if stopped {
                edit(&mem, |t| t.lifecycle = Lifecycle::Open);
            }
            let created = tmux.created.lock().unwrap().len();
            let calls = tmux.calls.lock().unwrap().len();
            remind(&app, &mem, "stale", PAST, "", false);
            *mem.after_due.lock().unwrap() = Some(hook);
            let report = app.fire_due(NOW, false).unwrap();
            let want = if stopped { Lifecycle::Open } else { Lifecycle::Done };
            assert_eq!((report.fired.len(), row(&mem, 0).lifecycle), (0, want), "stopped={stopped}");
            assert_eq!((tmux.created.lock().unwrap().len(), tmux.calls.lock().unwrap().len()), (created, calls));
            assert_eq!((pasted(&tmux, &mem).len(), queued(&app, &mem)), (0, 0));
            assert_eq!(row(&mem, 0).runtime, Runtime::None);
        }
    }
}

#[test]
fn a_session_start_of_a_live_working_session_does_not_paste_a_queued_reminder() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    remind(&app, &mem, "later", PAST, "", false);
    app.fire_due(NOW, false).unwrap();
    assert_eq!((pasted(&tmux, &mem).len(), queued(&app, &mem)), (0, 1));
    hook(&app, &mem, "SessionStart", None);
    assert_eq!((pasted(&tmux, &mem).len(), queued(&app, &mem), row(&mem, 0).turn), (0, 1, Turn::Working));
}

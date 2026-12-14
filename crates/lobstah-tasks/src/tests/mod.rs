mod attach;
mod bets;
mod create;
mod delayed;
mod esc;
mod exits;
mod firing;
mod folders;
mod idle;
mod input;
mod lifecycle;
mod moves;
mod pending_title;
mod star;
mod purge;
mod recover;
mod reminders;
mod replies;
mod send;
mod start_once;
mod sync;
mod turns;
use crate::*;
use exits::*;
use lifecycle::*;
use lobstah_core::ids::*;
use lobstah_core::naming::{self};
use lobstah_core::state::*;
use lobstah_core::task::*;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// A change to the reminders, run once between the due list read and the fire.
type DueHook = fn(&MemoryReminders);

/// Reads left before the change, and the change.
type Change = (usize, fn(&mut TaskRecord));

#[derive(Clone, Default)]
struct Mem {
    rows: Arc<Mutex<Vec<TaskRecord>>>,
    provisional: Arc<Mutex<Vec<TaskId>>>,
    paths: Arc<Mutex<Vec<(TaskId, String)>>>,
    adopted: Arc<Mutex<Vec<TaskId>>>,
    fail_is_adopted: Arc<std::sync::atomic::AtomicBool>,
    imported: Arc<Mutex<Vec<TaskId>>>,
    fail_is_imported: Arc<std::sync::atomic::AtomicBool>,
    replies: Arc<Mutex<Vec<(TaskId, String)>>>,
    prompts: Arc<Mutex<Vec<(TaskId, String)>>>,
    turns: Arc<MemoryTurns>,
    reminders: Arc<MemoryReminders>,
    bets: Arc<MemoryBets>,
    inputs: Arc<MemoryInputs>,
    activity: Arc<MemoryActivity>,
    fail_activity: bool,
    /// `set_states` fails for this task only.
    fail_states_for: Option<TaskId>,
    /// Runs once right after the due list is read, as another actor would between the list and the fire.
    after_due: Arc<Mutex<Option<DueHook>>>,
    fail_claim: Arc<std::sync::atomic::AtomicBool>,
    fail_requeue: Arc<std::sync::atomic::AtomicBool>,
    fail_next: Arc<std::sync::atomic::AtomicBool>,
    fail_turns: bool,
    fail_add_reply: bool,
    fail_set_pending: bool,
    pending: Arc<Mutex<Vec<(TaskId, String)>>>,
    starred: Arc<Mutex<Vec<(TaskId, String)>>>,
    fail_insert: bool,
    fail_task_paths: bool,
    fail_set_task_path: bool,
    fail_set_runtime_for: Option<TaskId>,
    fail_set_states: bool,
    /// Sleep before `set_states` writes, to open a window between a read and a write.
    states_delay: std::time::Duration,
    /// After this many more `list` calls, the first row is changed once, as another actor would between two reads.
    change_after: Arc<Mutex<Option<Change>>>,
    writes: Arc<AtomicUsize>,
}

impl Mem {
    /// Marks the folder of the task as adopted from the Go original.
    fn set_adopted(&self, id: &TaskId) {
        self.adopted.lock().unwrap().push(id.clone());
    }
}

impl InputStore for Mem {
    fn queue_input(
        &self,
        task: &TaskId,
        text: &str,
        source: &str,
        now: &str,
        max: usize,
    ) -> Result<Option<(i64, usize)>, AppError> {
        self.inputs.queue_input(task, text, source, now, max)
    }

    fn next_input(&self, task: &TaskId) -> Result<Option<QueuedInput>, AppError> {
        if self.fail_next.load(Ordering::SeqCst) {
            return Err(AppError::Storage);
        }
        self.inputs.next_input(task)
    }

    fn claim_input(&self, task: &TaskId, id: i64, now: &str) -> Result<bool, AppError> {
        if self.fail_claim.load(Ordering::SeqCst) {
            return Err(AppError::Storage);
        }
        self.inputs.claim_input(task, id, now)
    }

    fn requeue_input(&self, task: &TaskId, id: i64) -> Result<bool, AppError> {
        if self.fail_requeue.load(Ordering::SeqCst) {
            return Err(AppError::Storage);
        }
        self.inputs.requeue_input(task, id)
    }

    fn pending_inputs(&self, task: &TaskId) -> Result<usize, AppError> {
        self.inputs.pending_inputs(task)
    }

    fn add_marker(&self, task: &TaskId, text: &str, source: &str, now: &str) -> Result<(), AppError> {
        self.inputs.add_marker(task, text, source, now)
    }

    fn markers(&self, task: &TaskId) -> Result<Vec<MarkerRow>, AppError> {
        self.inputs.markers(task)
    }

    fn remove_marker(&self, id: i64) -> Result<(), AppError> {
        self.inputs.remove_marker(id)
    }
}

impl ReminderStore for Mem {
    fn due_reminders(&self, now: &str, limit: usize) -> Result<Vec<ReminderRow>, AppError> {
        let due = self.reminders.due_reminders(now, limit)?;
        let hook = self.after_due.lock().map_err(|_| AppError::Storage)?.take(); // no-mut: taken once
        if let Some(hook) = hook {
            hook(&self.reminders);
        }
        Ok(due)
    }

    fn mark_fired(&self, id: &str, via: &str, now: &str) -> Result<bool, AppError> {
        self.reminders.mark_fired(id, via, now)
    }

    fn set_stop_when_idle(&self, task: &TaskId, on: bool) -> Result<(), AppError> {
        self.reminders.set_stop_when_idle(task, on)
    }

    fn stop_when_idle(&self, task: &TaskId) -> Result<bool, AppError> {
        self.reminders.stop_when_idle(task)
    }

    fn insert_reminder(&self, row: &ReminderRow) -> Result<(), AppError> {
        self.reminders.insert_reminder(row)
    }

    fn list_reminders(&self, all: bool) -> Result<Vec<ReminderRow>, AppError> {
        self.reminders.list_reminders(all)
    }

    fn find_reminders(&self, id: &str) -> Result<Vec<ReminderRow>, AppError> {
        self.reminders.find_reminders(id)
    }

    fn cancel_reminder(&self, id: &str, now: &str) -> Result<bool, AppError> {
        self.reminders.cancel_reminder(id, now)
    }
}

impl TaskStore for Mem {
    fn insert(&self, task: &TaskRecord) -> Result<(), AppError> {
        if self.fail_insert {
            return Err(AppError::Storage);
        }
        self.rows.lock().map_err(|_| AppError::Storage)?.push(task.clone());
        Ok(())
    }

    fn insert_provisional(&self, task: &TaskRecord) -> Result<(), AppError> {
        self.insert(task)?;
        self.mark_provisional(&task.id)
    }

    fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: the seam edits it after the read
        let seen = rows.clone();
        let mut armed = self.change_after.lock().map_err(|_| AppError::Storage)?; // no-mut: the count goes down
        if let Some((left, change)) = armed.as_mut() {
            *left -= 1;
            if *left == 0 {
                let change = *change;
                *armed = None;
                if let Some(row) = rows.first_mut() {
                    change(row);
                }
            }
        }
        Ok(seen)
    }

    fn set_starred(&self, id: &TaskId, starred_at: Option<&str>, at: &str) -> Result<(), AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        at.clone_into(&mut row.updated_at);
        let mut all = self.starred.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.retain(|(t, _)| t != id);
        all.extend(starred_at.map(|s| (id.clone(), s.to_owned())));
        Ok(())
    }

    fn starred_at(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        let all = self.starred.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, s)| s.clone()))
    }

    fn set_title(&self, id: &TaskId, title: &str, at: &str) -> Result<(), AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        title.clone_into(&mut row.title);
        at.clone_into(&mut row.updated_at);
        self.provisional.lock().map_err(|_| AppError::Storage)?.retain(|p| p != id);
        Ok(())
    }

    fn mark_provisional(&self, id: &TaskId) -> Result<(), AppError> {
        self.provisional.lock().map_err(|_| AppError::Storage)?.push(id.clone());
        Ok(())
    }

    fn promote(&self, id: &TaskId, title: &str, slug: &str, at: &str) -> Result<bool, AppError> {
        let mut marks = self.provisional.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        if !marks.contains(id) {
            return Ok(false);
        }
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (row.title, row.slug) = (title.to_owned(), slug.to_owned());
        at.clone_into(&mut row.updated_at);
        marks.retain(|p| p != id);
        Ok(true)
    }

    fn set_task_path(&self, id: &TaskId, path: &str) -> Result<(), AppError> {
        if self.fail_set_task_path {
            return Err(AppError::Storage);
        }
        let mut paths = self.paths.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        paths.retain(|(p, _)| p != id);
        paths.push((id.clone(), path.to_owned()));
        Ok(())
    }

    fn is_adopted(&self, id: &TaskId) -> Result<bool, AppError> {
        if self.fail_is_adopted.load(Ordering::SeqCst) {
            return Err(AppError::Storage);
        }
        Ok(self.adopted.lock().map_err(|_| AppError::Storage)?.contains(id))
    }

    fn is_imported(&self, id: &TaskId) -> Result<bool, AppError> {
        if self.fail_is_imported.load(Ordering::SeqCst) {
            return Err(AppError::Storage);
        }
        Ok(self.imported.lock().map_err(|_| AppError::Storage)?.contains(id))
    }

    fn task_paths(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        if self.fail_task_paths {
            return Err(AppError::Storage);
        }
        Ok(self.paths.lock().map_err(|_| AppError::Storage)?.clone())
    }

    fn set_lifecycle(&self, id: &TaskId, lifecycle: Lifecycle, at: &str) -> Result<(), AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        row.lifecycle = lifecycle;
        at.clone_into(&mut row.updated_at);
        Ok(())
    }

    fn set_states(&self, id: &TaskId, runtime: Runtime, turn: Turn, at: &str) -> Result<(), AppError> {
        if self.fail_set_states || self.fail_states_for.as_ref() == Some(id) {
            return Err(AppError::Storage);
        }
        std::thread::sleep(self.states_delay);
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (row.runtime, row.turn) = (runtime, turn);
        at.clone_into(&mut row.updated_at);
        Ok(())
    }

    fn set_ended(&self, id: &TaskId, lc: Lifecycle, rt: Runtime, turn: Turn, at: &str) -> Result<(), AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (row.lifecycle, row.runtime, row.turn) = (lc, rt, turn);
        at.clone_into(&mut row.updated_at);
        Ok(())
    }

    fn set_runtime(&self, id: &TaskId, info: &RuntimeInfo, at: &str) -> Result<(), AppError> {
        if self.fail_set_runtime_for.as_ref() == Some(id) {
            return Err(AppError::Storage);
        }
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        row.runtime_id.clone_from(&info.runtime_id);
        (row.runtime, row.recovery, row.claude_started) = (info.runtime, info.recovery, info.claude_started);
        at.clone_into(&mut row.updated_at);
        Ok(())
    }

    fn add_reply(&self, id: &TaskId, body: &str, _at: &str, keep: usize) -> Result<(), AppError> {
        if self.fail_add_reply {
            return Err(AppError::Storage);
        }
        let mut all = self.replies.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.push((id.clone(), body.to_owned()));
        let mine: Vec<usize> = all.iter().enumerate().filter(|(_, (t, _))| t == id).map(|(i, _)| i).collect();
        let cut = mine.len().saturating_sub(keep);
        let gone: Vec<usize> = mine.into_iter().take(cut).collect();
        let mut index = 0; // no-mut: counts rows while retain walks them
        all.retain(|_| {
            index += 1;
            !gone.contains(&(index - 1))
        });
        Ok(())
    }

    fn replies(&self, id: &TaskId) -> Result<Vec<String>, AppError> {
        let all = self.replies.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().rev().filter(|(t, _)| t == id).map(|(_, b)| b.clone()).collect())
    }

    fn delete_replies(&self, id: &TaskId) -> Result<(), AppError> {
        self.replies.lock().map_err(|_| AppError::Storage)?.retain(|(t, _)| t != id);
        Ok(())
    }

    fn set_first_prompt(&self, id: &TaskId, prompt: &str) -> Result<(), AppError> {
        self.prompts.lock().map_err(|_| AppError::Storage)?.push((id.clone(), prompt.to_owned()));
        Ok(())
    }

    fn set_pending_title(&self, id: &TaskId, title: &str) -> Result<(), AppError> {
        if self.fail_set_pending {
            return Err(AppError::Storage);
        }
        let mut all = self.pending.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.retain(|(t, _)| t != id);
        if !title.is_empty() {
            all.push((id.clone(), title.to_owned()));
        }
        Ok(())
    }

    fn pending_title(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        let all = self.pending.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, p)| p.clone()))
    }

    fn first_prompt(&self, id: &TaskId) -> Result<String, AppError> {
        let all = self.prompts.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, p)| p.clone()).unwrap_or_default())
    }

    fn open_turn(&self, id: &TaskId, prompt: &str, now: &str) -> Result<(), AppError> {
        if self.fail_turns {
            return Err(AppError::Storage);
        }
        self.turns.open(id, prompt, now)
    }

    fn close_turn(&self, id: &TaskId, reply: Option<&str>, now: &str) -> Result<bool, AppError> {
        if self.fail_turns {
            return Err(AppError::Storage);
        }
        self.turns.close(id, reply, now)
    }

    fn count_finished_turns(&self, id: &TaskId) -> Result<usize, AppError> {
        self.turns.count_finished(id)
    }

    fn turns(&self, id: &TaskId) -> Result<Vec<TurnRow>, AppError> {
        self.turns.list(id)
    }

    fn delete(&self, id: &TaskId) -> Result<(), AppError> {
        let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: retain edits in place
        let before = rows.len();
        rows.retain(|t| t.id != *id);
        self.reminders.remove_task(id)?;
        self.inputs.remove_task(id)?;
        if rows.len() == before { Err(AppError::NotFound) } else { Ok(()) }
    }
}

impl ActivityStore for Mem {
    fn touch_activity(&self, id: &TaskId, at: &str) -> Result<(), AppError> {
        if self.fail_activity { Err(AppError::Storage) } else { self.activity.touch_activity(id, at) }
    }

    fn last_activity(&self, id: &TaskId) -> Result<String, AppError> {
        self.activity.last_activity(id)
    }
}

#[derive(Clone, Default)]
struct FakeTmux {
    created: Arc<Mutex<Vec<SessionSpec>>>,
    killed: Arc<Mutex<Vec<String>>>,
    calls: Arc<Mutex<Vec<String>>>,
    existing: Vec<String>,
    fail: bool,
    /// When set, `paste_text` fails with this error instead of `fail`.
    paste_fails: Option<PasteError>,
    kill_fails: bool,
    delay: std::time::Duration,
    kill_delay: std::time::Duration,
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    /// Every call fails the name check, as the real adapter does for a bad name. Nothing is logged.
    reject_names: bool,
    /// What `list_sessions` returns.
    listed: Vec<LiveSession>,
    list_fails: bool,
}

impl FakeTmux {
    fn log(&self, call: String) {
        if let Ok(calls) = self.calls.lock().as_deref_mut() {
            calls.push(call);
        }
    }
}

impl Tmux for FakeTmux {
    fn create_session(&self, spec: &SessionSpec) -> Result<(), AppError> {
        if self.reject_names {
            return Err(AppError::InvalidInput("bad name"));
        }
        self.log(format!("create:{}", spec.name));
        std::thread::sleep(self.delay);
        if self.fail {
            return Err(AppError::Runtime);
        }
        self.created.lock().map_err(|_| AppError::Runtime)?.push(spec.clone());
        Ok(())
    }

    fn has_session(&self, name: &SessionName) -> Result<bool, AppError> {
        if self.reject_names {
            return Err(AppError::InvalidInput("bad name"));
        }
        self.log(format!("has:{name}"));
        Ok(self.existing.iter().any(|n| n == name.as_str()))
    }

    fn kill_session(&self, name: &SessionName) -> Result<(), AppError> {
        if self.reject_names {
            return Err(AppError::InvalidInput("bad name"));
        }
        self.log(format!("kill:{name}"));
        let inside = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(inside, Ordering::SeqCst);
        std::thread::sleep(self.kill_delay);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.killed.lock().map_err(|_| AppError::Runtime)?.push(name.to_string());
        if self.kill_fails { Err(AppError::Runtime) } else { Ok(()) }
    }

    fn list_sessions(&self) -> Result<Vec<LiveSession>, AppError> {
        self.log("list".to_owned());
        if self.list_fails { Err(AppError::Runtime) } else { Ok(self.listed.clone()) }
    }

    fn send_line(&self, name: &SessionName, text: &str) -> Result<(), AppError> {
        self.log(format!("send:{name}:{text}"));
        if self.fail { Err(AppError::Runtime) } else { Ok(()) }
    }

    fn paste_text(&self, name: &SessionName, text: &str) -> Result<(), PasteError> {
        self.log(format!("paste:{name}:{text}"));
        if let Some(err) = &self.paste_fails {
            return Err(err.clone());
        }
        if self.fail { Err(PasteError::NothingSent(AppError::Runtime)) } else { Ok(()) }
    }

    fn send_key(&self, name: &SessionName, key: Key) -> Result<(), AppError> {
        self.log(format!("key:{name}:{key:?}"));
        if self.fail { Err(AppError::Runtime) } else { Ok(()) }
    }
}

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> String {
        "2030-01-02T03:04:05Z".to_owned()
    }
}

#[derive(Default)]
struct Seq(AtomicUsize);

impl IdSource for Seq {
    fn uuid_bytes(&self) -> [u8; 16] {
        let n = u32::try_from(self.0.fetch_add(1, Ordering::SeqCst) + 1).unwrap_or(0).to_be_bytes();
        [n[1], n[2], n[3], 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 0]
    }
}

fn launch() -> LaunchConfig {
    LaunchConfig {
        exe: "/bin/lobstah".to_owned(),
        claude_path: "/bin/claude".to_owned(),
        settings_path: "/cfg/claude-settings.json".to_owned(),
        socket: "/run/l.sock".to_owned(),
    }
}

fn make(mem: &Mem, tmux: &FakeTmux) -> Tasks {
    Tasks::new(Box::new(mem.clone()), Box::new(tmux.clone()), Box::new(Fixed), Box::new(Seq::default()), launch())
}

fn input(cwd: &str) -> NewTask {
    NewTask { origin: "desktop".to_owned(), cwd: cwd.to_owned(), launch_args: vec!["--x".to_owned()] }
}

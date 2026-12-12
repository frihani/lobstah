//! The routing over the real `PollLoop` with strict fakes: each test asserts the calls in order.
//! A fake lookup answers `Ok(None)` for an unknown place, as the store does. `bot_name` asks only for an `@` word.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lobstah_core::channel::Name;
use lobstah_core::channel::ids::{ActionId, MessageId, UserRef};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_delivery::{Batch, DeliveryError, FileRef, InEvent, InKind, Inbound};

use super::admit_tests::{allow, place};
use super::{CursorFault, CursorStore, Flows, Intake, Lines, LookupFailed, Pacer, PollLoop};

const LINES: Lines = Lines { unsupported: "UNSUPPORTED", unknown: "UNKNOWN", lookup_failed: "the topic lookup failed" };
const TASK: &str = "task-7";

struct Once<'a> {
    batch: Option<Batch>,
    stop: &'a AtomicBool,
}

impl Inbound for Once<'_> {
    fn poll(&mut self, _cursor: Option<&str>, _wait_s: u32) -> Result<Batch, DeliveryError> {
        self.stop.store(true, Ordering::SeqCst);
        Ok(self.batch.take().unwrap_or(Batch { events: Vec::new(), skipped: Vec::new(), next_cursor: None }))
    }
}

#[derive(Default)]
struct Cursor(RefCell<Vec<String>>);

impl CursorStore for Cursor {
    fn load(&self) -> Result<Option<String>, CursorFault> {
        Ok(None)
    }
    fn save(&self, next: &str) -> Result<(), CursorFault> {
        self.0.borrow_mut().push(next.to_owned());
        Ok(())
    }
}

struct NoClock;

impl Pacer for NoClock {
    fn sleep(&self, _d: Duration) {}
    fn jitter(&self) -> u64 {
        0
    }
}

/// Records every call in order. Thread "7" has a task, "9" fails the lookup, any other thread has no task.
#[derive(Default)]
struct Fake {
    calls: RefCell<Vec<String>>,
}

impl Fake {
    fn note(&self, line: String) {
        self.calls.borrow_mut().push(line);
    }
}

impl Flows for Fake {
    fn top_level(&self, at: &SurfaceRef) -> bool {
        self.note(format!("top {}", at.thread));
        at.thread.as_str() == "0"
    }
    fn task_at(&self, at: &SurfaceRef) -> Result<Option<String>, LookupFailed> {
        self.note(format!("lookup {}", at.thread));
        match at.thread.as_str() {
            "7" => Ok(Some(TASK.to_owned())),
            "9" => Err(LookupFailed),
            _ => Ok(None),
        }
    }
    fn bot_name(&self, text: &str) -> Option<String> {
        let word = text.split_whitespace().next().unwrap_or_default();
        if !word.starts_with('/') || !word.contains('@') {
            return None;
        }
        self.note("bot_name".to_owned());
        Some("LobstahBot".to_owned())
    }
    fn reply(&self, at: &SurfaceRef, line: &str) {
        self.note(format!("reply {} {line}", at.thread));
    }
    fn send_text(&self, task: &str, text: &str, at: &SurfaceRef) {
        self.note(format!("send {task} {} {text}", at.thread));
    }
    fn start_task(&self, text: &str, adopt: Option<&SurfaceRef>) {
        self.note(format!("new {text} {}", adopt.map_or("-", |a| a.thread.as_str())));
    }
    fn run_command(&self, at: &SurfaceRef, name: Name, args: &str) {
        self.note(format!("command {} {name:?} {args}", at.thread));
    }
    fn tap(&self, at: &SurfaceRef, on: &MessageRef, action: Option<&ActionId>, token: &str) {
        let id = action.map_or("bad", |a| a.as_str());
        self.note(format!("tap {} {} {id} {token}", at.thread, on.id));
    }
}

fn ev(id: i64, from: i64, thread: &str, kind: InKind) -> InEvent {
    InEvent {
        key: id.to_string(),
        from: Some(UserRef::from_number(from)),
        bot: false,
        surface: Some(place(22, thread)),
        kind,
        after: Some((id + 1).to_string()),
    }
}

fn text(id: i64, thread: &str, t: &str) -> InEvent {
    ev(id, 11, thread, InKind::Text { text: t.to_owned() })
}

fn tap_kind(thread: &str, data: Option<&str>) -> InKind {
    let on = MessageRef { surface: place(22, thread), id: MessageId::from_number(40) };
    match data {
        Some(d) => InKind::Tap { action: ActionId::parse(d).unwrap(), on, token: "q1".to_owned() },
        None => InKind::BadTap { on, token: "q1".to_owned() },
    }
}

struct Ran {
    calls: Vec<String>,
    logs: Vec<String>,
    cursors: Vec<String>,
}

fn run(events: Vec<InEvent>) -> Ran {
    let stop = AtomicBool::new(false);
    let next = events.last().and_then(|e| e.after.clone());
    let mut inbound = Once { batch: Some(Batch { events, skipped: Vec::new(), next_cursor: next }), stop: &stop }; // no-mut: poll takes &mut self
    let (cursors, fake, logs) = (Cursor::default(), Fake::default(), RefCell::new(Vec::new()));
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    let intake = Intake { label: "fake", allow: allow(11, 22), lines: LINES, flows: &fake, log: &log };
    PollLoop {
        name: "fake",
        inbound: &mut inbound,
        cursors: &cursors,
        handler: &intake,
        pacer: &NoClock,
        log: &log,
        stop: &stop,
        backoff_base: Duration::from_secs(1),
    }
    .run();
    Ran { calls: fake.calls.into_inner(), logs: logs.into_inner(), cursors: cursors.0.into_inner() }
}

/// Safety: a refused event reaches no flow of any kind. This test fails if the loop skips `admit`, if `admit`
/// always accepts, or if `handle` routes on its own.
#[test]
fn an_event_that_is_not_admitted_reaches_no_flow_and_leaves_one_id_line() {
    let kinds = [
        InKind::Text { text: "do the thing".to_owned() },
        InKind::Text { text: "/done".to_owned() },
        InKind::Text { text: "/run rm -rf x".to_owned() },
        tap_kind("7", Some("p:1:0")),
        tap_kind("7", None),
        InKind::Unsupported,
        InKind::Attachment {
            file: FileRef { id: "f".to_owned(), name: "a".to_owned(), size: 1 },
            caption: String::new(),
        },
        InKind::Command { name: "done".to_owned(), args: String::new() },
        InKind::Ignored,
    ];
    for (n, kind) in kinds.into_iter().enumerate() {
        let id = i64::try_from(n).unwrap() + 1;
        let foreign_user = ev(id, 99, "7", kind.clone());
        let foreign_chat = InEvent { surface: Some(place(23, "7")), ..ev(id, 11, "7", kind.clone()) };
        let bot = InEvent { bot: true, ..ev(id, 11, "7", kind) };
        for e in [foreign_user, foreign_chat, bot] {
            let r = run(vec![e]);
            assert!(r.calls.is_empty(), "{:?}", r.calls);
            assert_eq!(r.logs.len(), 1, "{:?}", r.logs);
            assert!(r.logs[0].starts_with(&format!("fake: update {id} dropped: ")), "{:?}", r.logs);
            assert_eq!(r.cursors, [(id + 1).to_string()]);
        }
    }
    let r = run(vec![text(5, "7", "hello")]);
    assert_eq!(r.calls, ["top 7", "lookup 7", &format!("send {TASK} 7 hello")]);
}

#[test]
fn a_drop_line_names_the_reason_and_the_sender_only() {
    let r = run(vec![ev(2, 99, "7", InKind::Text { text: "secret words".to_owned() })]);
    assert_eq!(r.logs, ["fake: update 2 dropped: sender not allowed, sender 99"]);
}

#[test]
fn a_service_event_from_the_allowed_sender_is_accepted_and_does_nothing() {
    let r = run(vec![ev(3, 11, "7", InKind::Ignored), ev(4, 99, "7", InKind::Ignored)]);
    assert!(r.calls.is_empty());
    assert_eq!(r.logs, ["fake: update 3 accepted", "fake: update 4 dropped: sender not allowed, sender 99"]);
    assert_eq!(r.cursors, ["4", "5"]);
}

#[test]
fn a_text_in_a_task_place_goes_to_the_task_after_one_lookup() {
    let r = run(vec![text(1, "7", "hello")]);
    assert_eq!(r.logs, ["fake: update 1 accepted"]);
    assert_eq!(r.calls, ["top 7", "lookup 7", "send task-7 7 hello"]);
}

#[test]
fn a_text_at_the_top_level_makes_a_task_with_no_lookup() {
    let r = run(vec![text(1, "0", "build it")]);
    assert_eq!(r.calls, ["top 0", "new build it -"]);
}

#[test]
fn a_text_in_a_place_with_no_task_makes_a_task_that_adopts_the_place() {
    let r = run(vec![text(1, "8", "build it")]);
    assert_eq!(r.calls, ["top 8", "lookup 8", "new build it 8"]);
}

#[test]
fn a_failed_lookup_logs_one_line_and_changes_nothing() {
    let r = run(vec![text(1, "9", "hello"), text(2, "9", "/odd")]);
    assert_eq!(r.calls, ["top 9", "lookup 9", "top 9", "lookup 9"]);
    let failed = r.logs.iter().filter(|l| l.as_str() == "fake: the topic lookup failed").count();
    assert_eq!(failed, 2);
}

#[test]
fn a_known_command_goes_to_the_command_seam_with_its_place() {
    let r = run(vec![text(1, "7", "/rename New title"), text(2, "0", "/tasks")]);
    assert_eq!(r.calls, ["command 7 Rename New title", "command 0 Tasks "]);
}

/// Safety: `/delete`, `/purge` and a free-text `/run` never reach Claude or a shell from here.
#[test]
fn delete_purge_and_free_text_run_are_never_run_or_sent() {
    let r = run(vec![
        text(1, "7", "/delete"),
        text(2, "7", "/purge now"),
        text(3, "0", "/delete"),
        text(4, "8", "/purge"),
        text(5, "7", "/run rm -rf x"),
    ]);
    let sends = r.calls.iter().filter(|c| c.starts_with("send") || c.starts_with("new")).count();
    assert_eq!(sends, 0, "{:?}", r.calls);
    assert_eq!(
        r.calls,
        [
            "top 7",
            "lookup 7",
            "reply 7 UNKNOWN",
            "top 7",
            "lookup 7",
            "reply 7 UNKNOWN",
            "top 0",
            "reply 0 UNKNOWN",
            "top 8",
            "lookup 8",
            "reply 8 UNKNOWN",
            "command 7 Run rm -rf x",
        ]
    );
}

#[test]
fn unknown_slash_text_goes_to_claude_in_a_task_place_only() {
    let r = run(vec![text(1, "7", "/compact now"), text(2, "0", "/compact"), text(3, "8", "/compact")]);
    assert_eq!(
        r.calls,
        [
            "top 7",
            "lookup 7",
            "send task-7 7 /compact now",
            "top 0",
            "reply 0 UNKNOWN",
            "top 8",
            "lookup 8",
            "reply 8 UNKNOWN",
        ]
    );
}

#[test]
fn another_bots_command_is_ignored_and_the_name_is_asked_in_order() {
    let r = run(vec![text(1, "7", "/done@otherbot"), text(2, "7", "/compact@LobstahBot")]);
    assert_eq!(r.calls, ["bot_name", "bot_name", "top 7", "lookup 7", "bot_name", "send task-7 7 /compact@LobstahBot"]);
}

#[test]
fn an_unsupported_item_and_a_file_get_the_fixed_reply_in_their_place() {
    let file = InKind::Attachment {
        file: FileRef { id: "f".to_owned(), name: "a".to_owned(), size: 1 },
        caption: "c".to_owned(),
    };
    let r = run(vec![ev(1, 11, "7", InKind::Unsupported), ev(2, 11, "0", file)]);
    assert_eq!(r.calls, ["reply 7 UNSUPPORTED", "reply 0 UNSUPPORTED"]);
}

#[test]
fn an_edit_from_the_allowed_sender_is_dropped_with_no_call() {
    let r = run(vec![ev(1, 11, "7", InKind::Edited)]);
    assert!(r.calls.is_empty());
    assert_eq!(r.logs, ["fake: update 1 dropped: kind not handled, sender 11"]);
}

/// Safety: a tap goes only through the tap seam, and free text that looks like a button id never does.
#[test]
fn a_tap_goes_to_the_tap_seam_and_free_text_never_does() {
    let r = run(vec![
        ev(1, 11, "7", tap_kind("7", Some("p:5:1"))),
        ev(2, 11, "7", tap_kind("7", None)),
        text(3, "7", "p:5:1"),
        text(4, "0", "Allow once"),
    ]);
    assert_eq!(
        r.calls,
        [
            "tap 7 40 p:5:1 q1",
            "tap 7 40 bad q1",
            "top 7",
            "lookup 7",
            "send task-7 7 p:5:1",
            "top 0",
            "new Allow once -"
        ]
    );
    assert_eq!(r.logs[0], "fake: update 1 accepted");
}

/// Safety: no log line holds message text, and an event that fails does not stop the next or replay itself.
#[test]
fn one_failure_does_not_stop_the_loop_or_replay_and_no_log_holds_text() {
    let words = "marker-words-xyz";
    let r =
        run(vec![text(1, "9", words), text(2, "7", words), ev(3, 99, "7", InKind::Text { text: words.to_owned() })]);
    assert_eq!(r.calls, ["top 9", "lookup 9", "top 7", "lookup 7", &format!("send task-7 7 {words}")]);
    assert_eq!(r.cursors, ["2", "3", "4"]);
    assert_eq!(r.logs.len(), 4);
    assert!(r.logs.iter().all(|l| !l.contains(words)), "{:?}", r.logs);
}

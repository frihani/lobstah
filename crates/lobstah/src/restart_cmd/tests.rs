use std::cell::{Cell, RefCell};
use std::io;
use std::time::Duration;

use super::*;
use crate::daemon_start::ServiceStart;

fn info(version: &str, pid: u32, at: &str) -> Ping {
    Ping { version: version.to_owned(), pid, started_at: at.to_owned(), socket: "/s".to_owned() }
}

fn dup(p: &Ping) -> Ping {
    Ping { version: p.version.clone(), pid: p.pid, started_at: p.started_at.clone(), socket: p.socket.clone() }
}

struct Fake {
    log: RefCell<Vec<String>>,
    old: Option<Ping>,
    new: Ping,
    signal: Signalled,
    /// The old process never exits.
    stubborn: bool,
    /// The new daemon never answers.
    mute: bool,
    stopped: Cell<bool>,
    started: Cell<bool>,
}

impl Fake {
    fn new(old: Option<Ping>, new: Ping) -> Self {
        Self {
            log: RefCell::default(),
            old,
            new,
            signal: Signalled::Sent,
            stubborn: false,
            mute: false,
            stopped: Cell::new(false),
            started: Cell::new(false),
        }
    }
    fn push(&self, what: &str) {
        self.log.borrow_mut().push(what.to_owned());
    }
    fn calls(&self) -> Vec<String> {
        self.log.borrow().iter().filter(|c| !c.starts_with("pause")).cloned().collect()
    }
}

impl Host for Fake {
    fn reachable(&self) -> bool {
        self.push("reachable");
        if self.stopped.get() { self.started.get() && !self.mute } else { self.old.is_some() }
    }
    fn start_service(&self) -> ServiceStart {
        self.push("service");
        ServiceStart::default()
    }
    fn spawn(&self) -> io::Result<()> {
        self.push("spawn");
        self.started.set(true);
        Ok(())
    }
    fn pause(&self, d: Duration) {
        self.push(&format!("pause {}ms", d.as_millis()));
    }
    fn socket(&self) -> String {
        "/s".to_owned()
    }
}

impl Control for Fake {
    fn ping(&self) -> Option<Ping> {
        self.push("ping");
        if self.stopped.get() {
            return (self.started.get() && !self.mute).then(|| dup(&self.new));
        }
        self.old.as_ref().map(dup)
    }
    fn terminate(&self, pid: u32) -> Signalled {
        self.push(&format!("term {pid}"));
        if self.signal == Signalled::Sent {
            self.stopped.set(!self.stubborn);
        }
        self.signal.clone()
    }
    fn alive(&self, pid: u32) -> bool {
        self.push(&format!("alive {pid}"));
        !self.stopped.get()
    }
}

fn run(f: &Fake) -> (Result<(), String>, String) {
    // no-mut: the writer needs &mut
    let mut out = Vec::new();
    let r = restart(f, &mut out).map_err(|e| e.to_string());
    (r, String::from_utf8_lossy(&out).into_owned())
}

#[test]
fn no_daemon_prints_nothing_to_restart_and_succeeds() {
    let f = Fake::new(None, info("1", 9, "t2"));
    assert_eq!(run(&f), (Ok(()), "no daemon is running, nothing to restart\n".to_owned()));
    assert_eq!(f.calls(), ["ping"]);
}

#[test]
fn a_restart_reports_the_same_version_with_the_new_pid() {
    let f = Fake::new(Some(info("1.0", 7, "t1")), info("1.0", 9, "t2"));
    assert_eq!(run(&f), (Ok(()), "daemon restarted: 1.0 (pid 9)\n".to_owned()));
}

#[test]
fn a_restart_reports_a_version_change() {
    let f = Fake::new(Some(info("1.0", 7, "t1")), info("1.1", 9, "t2"));
    assert_eq!(run(&f), (Ok(()), "daemon restarted: 1.0 -> 1.1 (pid 9)\n".to_owned()));
}

#[test]
fn the_restart_path_has_no_way_to_touch_tmux_or_a_task() {
    let f = Fake::new(Some(info("1.0", 7, "t1")), info("1.0", 9, "t2"));
    run(&f).0.unwrap();
    // The only calls: ping, signal the daemon pid, wait for that pid, start a daemon, ping.
    assert_eq!(f.calls(), ["ping", "term 7", "alive 7", "reachable", "service", "spawn", "reachable", "ping"]);
    let all = f.log.borrow().join(" ");
    for banned in ["tmux", "kill-session", "kill-server", "done", "complete", "archive"] {
        assert!(!all.contains(banned), "{banned}");
    }
}

#[test]
fn an_old_daemon_that_never_exits_gets_no_second_signal_and_no_start() {
    // no-mut: the test sets one field before the run
    let mut f = Fake::new(Some(info("1.0", 7, "t1")), info("1.0", 9, "t2"));
    f.stubborn = true;
    let (r, out) = run(&f);
    assert!(r.unwrap_err().contains("did not stop within 15s"));
    assert_eq!(out, "");
    assert_eq!(f.calls().iter().filter(|c| c.starts_with("term")).count(), 1);
    assert!(!f.calls().contains(&"spawn".to_owned()));
    assert_eq!(f.log.borrow().iter().filter(|c| *c == "pause 100ms").count(), 150);
}

#[test]
fn a_new_daemon_that_never_answers_gives_the_15s_error_after_trying_the_service() {
    // no-mut: the test sets one field before the run
    let mut f = Fake::new(Some(info("1.0", 7, "t1")), info("1.0", 9, "t2"));
    f.mute = true;
    let (r, _) = run(&f);
    let e = r.unwrap_err();
    assert!(e.starts_with("the daemon did not come back within 15s. Check `journalctl --user -u lobstah`"), "{e}");
    assert!(f.calls().contains(&"service".to_owned()));
    assert_eq!(f.calls().iter().filter(|c| *c == "spawn").count(), 1);
}

#[test]
fn a_refused_signal_names_the_pid_and_starts_nothing() {
    // no-mut: the test sets one field before the run
    let mut f = Fake::new(Some(info("1.0", 7, "t1")), info("1.0", 9, "t2"));
    f.signal = Signalled::Denied;
    assert_eq!(run(&f).0, Err("pid 7 belongs to another user, so it is not this user's daemon".to_owned()));
    f.signal = Signalled::Failed("boom".to_owned());
    assert_eq!(run(&f).0, Err("signal the daemon (pid 7): boom".to_owned()));
    assert!(!f.calls().contains(&"spawn".to_owned()));
}

#[test]
fn pid_1_and_our_own_pid_are_refused_before_any_signal() {
    for pid in [0, 1, std::process::id()] {
        let f = Fake::new(Some(info("1.0", pid, "t1")), info("1.0", 9, "t2"));
        let (r, _) = run(&f);
        assert!(r.is_err_and(|e| e.contains("Nothing was signalled")), "pid {pid}");
        assert!(!f.calls().iter().any(|c| c.starts_with("term")), "pid {pid}");
    }
}

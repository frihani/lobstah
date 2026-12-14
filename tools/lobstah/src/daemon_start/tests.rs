use std::cell::{Cell, RefCell};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use super::*;
use crate::setup_io::Outcome;
use crate::testdir::TestDir;

struct Fake {
    log: RefCell<Vec<String>>,
    /// The ping answers once this many pings have been made.
    answer_at: Cell<usize>,
    pings: Cell<usize>,
    service: ServiceStart,
    spawn_fails: bool,
}

impl Fake {
    fn new(answer_at: usize, service: ServiceStart) -> Self {
        Self {
            log: RefCell::default(),
            answer_at: Cell::new(answer_at),
            pings: Cell::new(0),
            service,
            spawn_fails: false,
        }
    }
    fn calls(&self) -> Vec<String> {
        self.log.borrow().iter().filter(|c| *c != "ping").cloned().collect()
    }
    fn count(&self, what: &str) -> usize {
        self.log.borrow().iter().filter(|c| *c == what).count()
    }
}

impl Host for Fake {
    fn reachable(&self) -> bool {
        self.log.borrow_mut().push("ping".to_owned());
        self.pings.set(self.pings.get() + 1);
        self.pings.get() > self.answer_at.get()
    }
    fn start_service(&self) -> ServiceStart {
        self.log.borrow_mut().push("service".to_owned());
        self.service
    }
    fn spawn(&self) -> io::Result<()> {
        self.log.borrow_mut().push("spawn".to_owned());
        if self.spawn_fails { Err(io::Error::other("no such file")) } else { Ok(()) }
    }
    fn pause(&self, d: Duration) {
        self.log.borrow_mut().push(format!("pause {}ms", d.as_millis()));
    }
    fn socket(&self) -> String {
        "/s/lobstah.sock".to_owned()
    }
}

const NONE: ServiceStart = ServiceStart { started: false, installed: false };
const STARTED: ServiceStart = ServiceStart { started: true, installed: true };

fn text(buf: &[u8]) -> String {
    String::from_utf8_lossy(buf).into_owned()
}

#[test]
fn a_reachable_daemon_returns_at_once_and_prints_nothing() {
    let host = Fake::new(0, STARTED);
    // no-mut: the writer needs &mut
    let mut err = Vec::new();
    ensure(&host, &mut err).unwrap();
    assert_eq!((host.calls(), text(&err)), (vec![], String::new()));
}

#[test]
fn an_installed_service_is_started_and_nothing_is_spawned() {
    let host = Fake::new(2, STARTED);
    // no-mut: the writer needs &mut
    let mut err = Vec::new();
    ensure(&host, &mut err).unwrap();
    assert_eq!(host.count("service"), 1);
    assert_eq!(host.count("spawn"), 0);
    assert_eq!(text(&err), "");
}

#[test]
fn no_unit_spawns_once_and_prints_the_hint() {
    let host = Fake::new(1, NONE);
    // no-mut: the writer needs &mut
    let mut err = Vec::new();
    ensure(&host, &mut err).unwrap();
    assert_eq!((host.count("service"), host.count("spawn")), (1, 1));
    assert_eq!(
        text(&err),
        "lobstah: started a daemon for this session. Run `lobstah setup` to install it as a user service so it starts on login.\n"
    );
}

#[test]
fn a_failed_service_start_still_spawns_and_prints_no_hint() {
    let host = Fake::new(1, ServiceStart { started: false, installed: true });
    // no-mut: the writer needs &mut
    let mut err = Vec::new();
    ensure(&host, &mut err).unwrap();
    assert_eq!(host.count("spawn"), 1);
    assert_eq!(text(&err), "");
}

#[test]
fn no_answer_in_5s_is_one_attempt_with_50_pings_100ms_apart_and_the_go_text() {
    let host = Fake::new(usize::MAX, NONE);
    let e = ensure(&host, &mut Vec::new()).unwrap_err().to_string();
    assert_eq!(
        e,
        "the Lobstah daemon did not answer on /s/lobstah.sock within 5s. Run `lobstah daemon` in another terminal to see why"
    );
    assert_eq!(host.count("spawn"), 1);
    assert_eq!(host.count("pause 100ms"), 50);
    assert_eq!(host.count("ping"), 51);
}

#[test]
fn a_spawn_failure_names_the_cause_and_waits_for_nothing() {
    // no-mut: the test sets one field before the run
    let mut host = Fake::new(usize::MAX, NONE);
    host.spawn_fails = true;
    let e = ensure(&host, &mut Vec::new()).unwrap_err().to_string();
    assert_eq!(e, "could not start the Lobstah daemon: no such file");
    assert_eq!(host.count("pause 100ms"), 0);
}

#[test]
fn spawn_only_never_asks_the_service_manager() {
    let host = Fake::new(1, STARTED);
    assert_eq!(bring_up(&host, Plan::SpawnOnly, WAIT).unwrap(), Up::Started { installed: false });
    assert_eq!((host.count("service"), host.count("spawn")), (0, 1));
}

#[test]
fn detach_reports_a_started_and_an_already_running_daemon() {
    // no-mut: the writer needs &mut
    let mut out = Vec::new();
    crate::daemon_cmd::detach(&Fake::new(1, NONE), &mut out).unwrap();
    crate::daemon_cmd::detach(&Fake::new(0, NONE), &mut out).unwrap();
    assert_eq!(text(&out), "The daemon started.\nA daemon is already running.\n");
    let e = crate::daemon_cmd::detach(&Fake::new(usize::MAX, NONE), &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("did not answer"), "{e}");
}

struct Runs {
    seen: RefCell<Vec<String>>,
    fail_check: bool,
}

impl Runner for Runs {
    fn run(&self, c: &Cmd) -> io::Result<Outcome> {
        self.seen.borrow_mut().push(c.to_string());
        let first = self.seen.borrow().len() == 1;
        Ok(Outcome { code: Some(i32::from(first && self.fail_check)), stderr: String::new() })
    }
}

fn runs(fail_check: bool) -> Runs {
    Runs { seen: RefCell::default(), fail_check }
}

#[test]
fn linux_checks_then_starts_the_user_unit() {
    let r = runs(false);
    assert_eq!(service_start(&r, Platform::Linux, 501), STARTED);
    assert_eq!(
        *r.seen.borrow(),
        ["systemctl --user is-enabled lobstah.service", "systemctl --user start lobstah.service"]
    );
}

#[test]
fn macos_prints_then_kickstarts_the_gui_label() {
    let r = runs(false);
    assert_eq!(service_start(&r, Platform::Macos, 501), STARTED);
    assert_eq!(
        *r.seen.borrow(),
        ["launchctl print gui/501/com.lobstah.daemon", "launchctl kickstart gui/501/com.lobstah.daemon"]
    );
}

#[test]
fn a_failed_check_skips_the_start() {
    let r = runs(true);
    assert_eq!(service_start(&r, Platform::Linux, 501), NONE);
    assert_eq!(r.seen.borrow().len(), 1);
}

#[test]
fn the_log_is_mode_0600_and_appends() {
    let dir = TestDir::new();
    let logs = dir.0.join("logs");
    for line in ["a\n", "b\n"] {
        io::Write::write_all(&mut open_log(&logs).unwrap(), line.as_bytes()).unwrap();
    }
    let file = logs.join("daemon.log");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "a\nb\n");
}

#[test]
fn only_the_go_commands_start_a_daemon() {
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    for yes in [
        "new",
        "lead",
        "list",
        "done",
        "attach",
        "recover",
        "stop",
        "esc",
        "delete",
        "rename",
        "remind",
        "purge",
        "send-photo",
        "keep",
        "sync",
        "learn",
    ] {
        assert!(wants_daemon(&args(&[yes]), false), "{yes}");
    }
    for no in
        ["find", "maintain", "doctor", "hook", "setup", "daemon", "import", "restart", "run", "runtime", "version"]
    {
        assert!(!wants_daemon(&args(&[no]), true), "{no}");
    }
    assert!(wants_daemon(&args(&["--help", "list"]), false));
    for interactive in [true, false] {
        assert!(!wants_daemon(&[], interactive), "bare, terminal={interactive}");
        for none in [&["help"][..], &["version"], &["--version"], &["-V"], &["--help"], &["-h"]] {
            assert!(!wants_daemon(&args(none), interactive), "{none:?}");
        }
        assert!(wants_daemon(&args(&["list"]), interactive));
    }
}

#[test]
fn the_new_session_step_runs_first_and_a_failure_is_tolerated() {
    let order = RefCell::new(Vec::<String>::new());
    let r = child_setup(
        || {
            order.borrow_mut().push("setsid".to_owned());
            Err(io::Error::other("EPERM"))
        },
        || {
            order.borrow_mut().push("hup".to_owned());
            Ok(())
        },
        |line| order.borrow_mut().push(format!("log: {line}")),
    );
    assert!(r.is_ok());
    assert_eq!(*order.borrow(), ["setsid", "log: lobstah: could not start a new session: EPERM", "hup"]);
}

#[test]
fn a_working_new_session_logs_nothing() {
    let order = RefCell::new(Vec::<String>::new());
    let r = child_setup(
        || {
            order.borrow_mut().push("setsid".to_owned());
            Ok(())
        },
        || {
            order.borrow_mut().push("hup".to_owned());
            Ok(())
        },
        |line| order.borrow_mut().push(line.to_owned()),
    );
    assert!(r.is_ok());
    assert_eq!(*order.borrow(), ["setsid", "hup"]);
}

#[test]
fn only_a_socket_other_than_the_default_skips_the_auto_start() {
    let default = Path::new("/state/lobstah.sock");
    assert!(!other_socket(None, default));
    assert!(!other_socket(Some(default), default), "a managed session of the default daemon may start it");
    assert!(other_socket(Some(Path::new("/sandbox/x.sock")), default));
}

#[test]
fn a_failed_resolve_skips_the_start_only_with_an_own_socket() {
    let failed: Result<u8, &str> = Err("no home");
    assert_eq!(resolved_or_skip(Some(Path::new("/sandbox/x.sock")), failed), Ok(None));
    assert_eq!(resolved_or_skip(None, failed), Err("no home"));
    assert_eq!(resolved_or_skip(Some(Path::new("/sandbox/x.sock")), Ok::<_, &str>(7)), Ok(Some(7)));
    assert_eq!(resolved_or_skip(None, Ok::<_, &str>(7)), Ok(Some(7)));
}

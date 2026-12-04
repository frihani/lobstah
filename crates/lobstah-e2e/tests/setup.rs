//! Stage 7: `lobstah setup`, which installs the daemon as a launchd agent (macOS) or a systemd user unit (Linux).
//! A case skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.
//! Every run uses a fake service manager and a service directory inside the sandbox. No case calls a real one.
//! Expectations follow the current OS with `cfg!(target_os)`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Sandbox, ServiceBox, SetupOpts};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const MAC: bool = cfg!(target_os = "macos");
/// Full: `lobstah: tmux was not found on PATH; install it first`
const ERR_TMUX: &str = "tmux was not found";
/// Full: `lobstah: claude was not found on PATH; install Claude Code first`
const ERR_CLAUDE: &str = "claude was not found";
/// Full: `lobstah: bad label "<label>": ...`
const ERR_LABEL: &str = "bad label";
/// Full: `nothing to remove: <path> does not exist`
const OUT_NOTHING: &str = "nothing to remove";
/// Dry run first line: `dry run: nothing is written and no command runs`
const OUT_DRY: &str = "dry run";

/// A directory entry name and its modification time.
type Entry = (String, Option<std::time::SystemTime>);

struct Ctx {
    sb: Sandbox,
    svc: ServiceBox,
    bin: PathBuf,
}

fn ctx() -> Option<Ctx> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    // Names a helper this file does not use, so the shared module has no dead code here.
    let _shared: fn(&Sandbox) -> lobstah_e2e::Daemon<'_> = common::started;
    let sb = common::sandbox(&bin);
    let svc = sb.service_box().unwrap();
    Some(Ctx { sb, svc, bin })
}

/// A fake executable file in `dir`.
fn tool(dir: &Path, name: &str) {
    let path = dir.join(name);
    fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A context whose PATH holds tmux and claude.
fn ready() -> Option<Ctx> {
    let c = ctx()?;
    tool(&c.sb.path_dir(), "claude");
    Some(c)
}

fn default_name() -> &'static str {
    if MAC { "com.lobstah.daemon.plist" } else { "lobstah.service" }
}

fn default_label() -> &'static str {
    if MAC { "com.lobstah.daemon" } else { "lobstah.service" }
}

fn file_for(c: &Ctx, label: &str) -> PathBuf {
    c.svc.dir.join(if MAC { format!("{label}.plist") } else { format!("{label}.service") })
}

fn uid() -> String {
    let o = std::process::Command::new("/usr/bin/id").arg("-u").output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

fn env_value(c: &Ctx, key: &str) -> String {
    c.sb.env().iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap()
}

fn run(c: &Ctx, args: &[&str]) -> lobstah_e2e::Output {
    c.sb.setup(&c.svc, args, &SetupOpts::default()).unwrap()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let names: BTreeSet<String> = fs::read_dir(dir)
        .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.into_iter().collect()
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_owned()).collect()
}

/// The calls a fresh install makes, for `label`.
fn load_calls(c: &Ctx, label: &str) -> Vec<Vec<String>> {
    if MAC {
        vec![
            argv(&["enable", &format!("gui/{}/{label}", uid())]),
            argv(&["bootstrap", &format!("gui/{}", uid()), &file_for(c, label).to_string_lossy()]),
        ]
    } else {
        vec![argv(&["--user", "daemon-reload"]), argv(&["--user", "enable", "--now", &format!("{label}.service")])]
    }
}

fn stop_call(label: &str) -> Vec<String> {
    if MAC {
        argv(&["bootout", &format!("gui/{}/{label}", uid())])
    } else {
        argv(&["--user", "stop", &format!("{label}.service")])
    }
}

/// The verb the fake sees for the stop call, and an exit code that means "not loaded".
fn gone() -> (&'static str, i32) {
    if MAC { ("bootout", 113) } else { ("stop", 5) }
}

fn exe_line(c: &Ctx) -> String {
    let exe = fs::canonicalize(&c.bin).unwrap().to_string_lossy().into_owned();
    if MAC {
        format!("<string>{exe}</string>\n    <string>daemon</string>")
    } else {
        format!("ExecStart=\"{exe}\" daemon\n")
    }
}

#[test]
fn u01_setup_writes_the_default_file_with_mode_0644_and_leaves_no_temp_file() {
    let Some(c) = ready() else { return };
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let file = c.svc.dir.join(default_name());
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(listing(&c.svc.dir), [default_name()]);
    assert!(o.stdout.contains(&file.to_string_lossy().into_owned()), "{}", o.stdout);
}

#[test]
fn u02_the_file_runs_the_canonical_binary_with_daemon_and_a_full_path() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let body = text(&c.svc.dir.join(default_name()));
    assert!(body.contains(&exe_line(&c)), "{body}");
    let path_dirs = [c.sb.path_dir().to_string_lossy().into_owned(), "/usr/bin".to_owned(), "/bin".to_owned()];
    let value = body.lines().find(|l| l.contains("/usr/bin") && l.contains(':')).unwrap();
    for dir in path_dirs {
        assert!(value.contains(&dir), "{dir} missing in {value}");
    }
}

#[test]
fn u03_the_file_logs_under_the_state_directory_and_restarts_after_failure() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let body = text(&c.svc.dir.join(default_name()));
    let logs = format!("{}/logs", env_value(&c, "LOBSTAH_STATE_DIR"));
    assert!(body.contains(&format!("{logs}/daemon.log")), "{body}");
    assert!(Path::new(&logs).is_dir());
    if MAC {
        assert!(body.contains("<key>RunAtLoad</key>\n  <true/>"), "{body}");
        assert!(body.contains("<key>KeepAlive</key>"), "{body}");
    } else {
        assert!(body.contains("Restart=on-failure\n"), "{body}");
        assert!(body.contains("WantedBy=default.target\n"), "{body}");
    }
}

#[test]
fn u04_stopping_the_job_leaves_tmux_alone() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let body = text(&c.svc.dir.join(default_name()));
    if MAC {
        assert!(body.contains("<key>AbandonProcessGroup</key>\n  <true/>"), "{body}");
    } else {
        assert!(body.contains("KillMode=process\n"), "{body}");
    }
}

#[test]
fn u05_set_variables_pass_through_and_unset_ones_do_not() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let body = text(&c.svc.dir.join(default_name()));
    for key in ["LOBSTAH_STATE_DIR", "LOBSTAH_CONFIG_DIR", "LOBSTAH_TMUX_SOCKET"] {
        assert!(body.contains(key), "{key} missing in {body}");
        assert!(body.contains(&env_value(&c, key)), "value of {key} missing in {body}");
    }
    let opts = SetupOpts {
        unset: ["LOBSTAH_STATE_DIR", "LOBSTAH_CONFIG_DIR", "LOBSTAH_TMUX_SOCKET"].map(String::from).to_vec(),
        ..SetupOpts::default()
    };
    let o = c.sb.setup(&c.svc, &["setup", "--label", "u05.other"], &opts).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let bare = text(&file_for(&c, "u05.other"));
    for key in ["LOBSTAH_STATE_DIR", "LOBSTAH_CONFIG_DIR", "LOBSTAH_TMUX_SOCKET"] {
        assert!(!bare.contains(key), "{key} found in {bare}");
    }
}

#[test]
fn u06_the_label_comes_from_the_flag_or_the_environment_and_the_flag_wins() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup", "--label", "u06.flag"]).status, Some(0));
    let flagged = text(&file_for(&c, "u06.flag"));
    assert!(flagged.contains(if MAC { "<string>u06.flag</string>" } else { "daemon" }));
    let opts = SetupOpts { label_env: Some("u06.env".to_owned()), ..SetupOpts::default() };
    assert_eq!(c.sb.setup(&c.svc, &["setup"], &opts).unwrap().status, Some(0));
    assert!(file_for(&c, "u06.env").exists());
    assert_eq!(c.sb.setup(&c.svc, &["setup", "--label", "u06.win"], &opts).unwrap().status, Some(0));
    assert!(file_for(&c, "u06.win").exists());
    assert_eq!(listing(&c.svc.dir).len(), 3, "{:?}", listing(&c.svc.dir));
}

#[test]
fn u07_a_first_install_stops_by_label_then_loads_and_prints_a_line_per_action() {
    let Some(c) = ready() else { return };
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let label = default_label().trim_end_matches(".service");
    let want: Vec<Vec<String>> = std::iter::once(stop_call(label)).chain(load_calls(&c, label)).collect();
    assert_eq!(c.svc.calls(), want);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert!(lines.iter().any(|l| l.starts_with("wrote ")), "{lines:?}");
    assert_eq!(lines.iter().filter(|l| l.starts_with("ran: ")).count(), c.svc.calls().len(), "{lines:?}");
}

#[test]
fn u08_an_existing_file_is_stopped_backed_up_and_replaced_even_when_the_job_is_not_loaded() {
    let Some(c) = ready() else { return };
    let file = c.svc.dir.join(default_name());
    fs::create_dir_all(&c.svc.dir).unwrap();
    fs::write(&file, "old content\n").unwrap();
    let (verb, code) = gone();
    c.svc.exit_with(verb, code).unwrap();
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let label = default_label().trim_end_matches(".service");
    let calls = c.svc.calls();
    assert_eq!(calls[0], stop_call(label), "{calls:?}");
    assert_eq!(calls[1..], load_calls(&c, label)[..]);
    assert_ne!(text(&file), "old content\n");
    assert_eq!(text(&c.svc.dir.join(format!("{}.bak", default_name()))), "old content\n");
}

#[test]
fn u09_no_backup_is_made_when_the_content_is_the_same_or_the_file_is_new() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    assert_eq!(listing(&c.svc.dir), [default_name()]);
    assert_eq!(c.svc.calls()[load_calls(&c, "x").len() + 1], stop_call(default_label().trim_end_matches(".service")));
}

#[test]
fn u10_dry_run_prints_the_plan_and_changes_nothing() {
    let Some(c) = ready() else { return };
    let o = run(&c, &["setup", "--dry-run"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let file = c.svc.dir.join(default_name());
    assert!(o.stdout.starts_with(OUT_DRY), "{}", o.stdout);
    assert!(o.stdout.contains(&file.to_string_lossy().into_owned()), "{}", o.stdout);
    assert!(o.stdout.contains(&exe_line(&c)), "{}", o.stdout);
    let first = &load_calls(&c, default_label().trim_end_matches(".service"))[0];
    assert!(o.stdout.contains(&first.join(" ")), "{}", o.stdout);
    assert!(!c.svc.dir.exists());
    assert!(c.svc.calls().is_empty());
    assert!(!Path::new(&env_value(&c, "LOBSTAH_STATE_DIR")).join("logs").exists());
}

#[test]
fn u11_remove_unloads_the_job_and_deletes_the_file() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let before = c.svc.calls().len();
    let o = run(&c, &["setup", "--remove"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(!c.svc.dir.join(default_name()).exists());
    let calls = c.svc.calls();
    let label = default_label().trim_end_matches(".service");
    let want = if MAC {
        vec![stop_call(label)]
    } else {
        vec![argv(&["--user", "disable", "--now", "lobstah.service"]), argv(&["--user", "daemon-reload"])]
    };
    assert_eq!(calls[before..], want[..]);
}

#[test]
fn u12_remove_of_a_missing_file_exits_0_with_a_clear_line_and_still_stops_the_job() {
    let Some(c) = ready() else { return };
    let o = run(&c, &["setup", "--remove"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains(OUT_NOTHING), "{}", o.stdout);
    assert_eq!(c.svc.calls(), [stop_call(default_label().trim_end_matches(".service"))]);
}

#[test]
fn u13_remove_takes_the_label() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup", "--label", "u13.one"]).status, Some(0));
    assert_eq!(run(&c, &["setup", "--label", "u13.two"]).status, Some(0));
    assert_eq!(run(&c, &["setup", "--remove", "--label", "u13.one"]).status, Some(0));
    assert!(!file_for(&c, "u13.one").exists());
    assert!(file_for(&c, "u13.two").exists());
}

#[test]
fn u14_a_missing_tmux_is_refused_before_any_change() {
    let Some(c) = ctx() else { return };
    let only_claude = c.sb.root().join("p2");
    fs::create_dir(&only_claude).unwrap();
    tool(&only_claude, "claude");
    let opts = SetupOpts { path: Some(only_claude), ..SetupOpts::default() };
    let o = c.sb.setup(&c.svc, &["setup"], &opts).unwrap();
    assert_ne!(o.status, Some(0));
    assert!(o.stderr.starts_with("lobstah: ") && o.stderr.contains(ERR_TMUX), "{}", o.stderr);
    assert!(!c.svc.dir.exists() && c.svc.calls().is_empty());
    assert!(!Path::new(&env_value(&c, "LOBSTAH_STATE_DIR")).join("logs").exists());
}

#[test]
fn u15_a_missing_claude_is_refused_before_any_change() {
    let Some(c) = ctx() else { return };
    let o = run(&c, &["setup"]);
    assert_ne!(o.status, Some(0));
    assert!(o.stderr.starts_with("lobstah: ") && o.stderr.contains(ERR_CLAUDE), "{}", o.stderr);
    assert!(!c.svc.dir.exists() && c.svc.calls().is_empty());
    let o = run(&c, &["setup", "--dry-run"]);
    assert_ne!(o.status, Some(0));
}

#[test]
fn u16_a_bad_label_is_refused_before_any_change() {
    let Some(c) = ready() else { return };
    for bad in ["../x", "a/b", "a b", ".hidden"] {
        let o = run(&c, &["setup", "--label", bad]);
        assert_ne!(o.status, Some(0), "{bad}");
        assert!(o.stderr.contains(ERR_LABEL), "{}", o.stderr);
    }
    assert!(!c.svc.dir.exists() && c.svc.calls().is_empty());
}

#[test]
fn u17_a_failing_manager_command_fails_setup_and_names_the_command() {
    let Some(c) = ready() else { return };
    let verb = if MAC { "bootstrap" } else { "daemon-reload" };
    c.svc.exit_with(verb, 1).unwrap();
    let o = run(&c, &["setup"]);
    assert_ne!(o.status, Some(0));
    assert!(o.stderr.contains("failed (exit 1)") && o.stderr.contains(verb), "{}", o.stderr);
}

#[test]
fn u18_a_failing_stop_that_is_not_a_not_loaded_code_leaves_the_old_file() {
    let Some(c) = ready() else { return };
    let file = c.svc.dir.join(default_name());
    fs::create_dir_all(&c.svc.dir).unwrap();
    fs::write(&file, "old content\n").unwrap();
    c.svc.exit_with(gone().0, 1).unwrap();
    let o = run(&c, &["setup"]);
    assert_ne!(o.status, Some(0));
    assert_eq!(text(&file), "old content\n");
    assert_eq!(c.svc.calls().len(), 1);
}

#[test]
fn u19_the_harness_runs_setup_only_with_overrides_inside_the_sandbox() {
    let Some(c) = ready() else { return };
    // The plain CLI gate still refuses setup.
    assert!(c.sb.cli(&["setup"]).unwrap_err().to_string().contains("forbidden"));
    // Another command is not run through the setup path.
    assert!(c.sb.setup(&c.svc, &["daemon"], &SetupOpts::default()).is_err());
    // A manager or directory outside the sandbox is refused before a process starts.
    let outside = ServiceBox { manager: PathBuf::from("/usr/bin/true"), ..c.svc.clone() };
    assert!(c.sb.setup(&outside, &["setup"], &SetupOpts::default()).is_err());
    let outside = ServiceBox { dir: PathBuf::from("/usr/lib/systemd/user"), ..c.svc.clone() };
    assert!(c.sb.setup(&outside, &["setup"], &SetupOpts::default()).is_err());
    assert!(c.svc.calls().is_empty());
}

#[test]
fn u20_a_setup_and_remove_cycle_leaves_the_real_service_directories_unchanged() {
    let Some(c) = ready() else { return };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let real = [home.join(".config/systemd/user"), home.join("Library/LaunchAgents")];
    let snapshot = || -> Vec<(PathBuf, Vec<Entry>)> {
        real.iter()
            .map(|d| {
                let items = listing(d)
                    .into_iter()
                    .map(|n| (n.clone(), fs::metadata(d.join(&n)).and_then(|m| m.modified()).ok()))
                    .collect();
                (d.clone(), items)
            })
            .collect()
    };
    let before = snapshot();
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    assert_eq!(run(&c, &["setup", "--remove"]).status, Some(0));
    assert_eq!(snapshot(), before);
}

/// The first argument that is not `--user`, for each call.
fn verbs(c: &Ctx) -> Vec<String> {
    c.svc.calls().iter().filter_map(|a| a.iter().find(|x| *x != "--user").cloned()).collect()
}

/// The directories in the PATH value of a service file.
fn service_dirs(body: &str) -> Vec<String> {
    let line = body.lines().find(|l| l.contains("/usr/bin") && l.contains(':')).unwrap().trim();
    let value = if MAC {
        line.trim_start_matches("<string>").trim_end_matches("</string>")
    } else {
        line.split_once("PATH=").unwrap().1.trim_end_matches('"')
    };
    value.split(':').map(str::to_owned).collect()
}

fn exe_dir(c: &Ctx) -> String {
    fs::canonicalize(&c.bin).unwrap().parent().unwrap().to_string_lossy().into_owned()
}

fn retry_lines(o: &lobstah_e2e::Output) -> usize {
    o.stdout.lines().filter(|l| l.starts_with("retry ")).count()
}

#[test]
fn u21_an_install_with_no_file_still_stops_the_job_by_label_first() {
    let Some(c) = ready() else { return };
    let (verb, code) = gone();
    c.svc.exit_with(verb, code).unwrap();
    let o = run(&c, &["setup", "--label", "u21.x"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let calls = c.svc.calls();
    assert_eq!(calls[0], stop_call("u21.x"), "{calls:?}");
    assert_eq!(calls[1..], load_calls(&c, "u21.x")[..]);
    assert!(o.stdout.contains("not loaded, ignored"), "{}", o.stdout);
    assert!(file_for(&c, "u21.x").exists());
}

#[test]
fn u22_a_remove_with_no_file_still_stops_the_job_and_a_real_stop_error_fails() {
    let Some(c) = ready() else { return };
    let (verb, code) = gone();
    c.svc.exit_with(verb, code).unwrap();
    let o = run(&c, &["setup", "--remove", "--label", "u22.x"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains(OUT_NOTHING) && o.stdout.contains("not loaded, ignored"), "{}", o.stdout);
    assert_eq!(c.svc.calls(), [stop_call("u22.x")]);
    c.svc.exit_with(verb, 1).unwrap();
    assert_ne!(run(&c, &["setup", "--remove", "--label", "u22.x"]).status, Some(0));
}

#[test]
fn u23_the_job_is_stopped_before_the_write_and_enabled_before_it_is_bootstrapped() {
    let Some(c) = ready() else { return };
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let want: &[&str] = if MAC { &["bootout", "enable", "bootstrap"] } else { &["stop", "daemon-reload", "enable"] };
    assert_eq!(verbs(&c), want);
    let label = default_label();
    let enable = if MAC {
        argv(&["enable", &format!("gui/{}/{label}", uid())])
    } else {
        argv(&["--user", "enable", "--now", label])
    };
    assert_eq!(c.svc.calls()[1 + usize::from(!MAC)], enable);
}

#[test]
fn u24_a_busy_load_is_tried_again_five_times_then_fails_with_the_hint_and_keeps_the_file() {
    let Some(c) = ready() else { return };
    let verb = if MAC { "bootstrap" } else { "enable" };
    c.svc.exit_with(verb, 5).unwrap();
    let o = run(&c, &["setup"]);
    assert_ne!(o.status, Some(0));
    let tries = verbs(&c).iter().filter(|v| *v == verb).count();
    // macOS tries the first run plus five retries. Linux never retries.
    assert_eq!((tries, retry_lines(&o)), if MAC { (6, 5) } else { (1, 0) }, "{}", o.stdout);
    let file = c.svc.dir.join(default_name());
    assert!(file.exists());
    assert!(o.stderr.contains(&file.to_string_lossy().into_owned()), "{}", o.stderr);
    assert!(o.stderr.contains("lobstah setup") && o.stderr.contains("again"), "{}", o.stderr);
}

#[test]
fn u25_a_busy_load_that_clears_on_a_later_try_succeeds() {
    let Some(c) = ready() else { return };
    let verb = if MAC { "bootstrap" } else { "enable" };
    c.svc.fail_first(verb, 5, 2).unwrap();
    let o = run(&c, &["setup"]);
    let tries = verbs(&c).iter().filter(|v| *v == verb).count();
    if MAC {
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        assert_eq!((tries, retry_lines(&o)), (3, 2), "{}", o.stdout);
        assert!(o.stdout.contains("retry 1 of 5: "), "{}", o.stdout);
    } else {
        assert_ne!(o.status, Some(0));
        assert_eq!((tries, retry_lines(&o)), (1, 0));
    }
}

#[test]
fn u26_the_service_path_follows_the_setup_path_in_order_without_repeats() {
    let Some(c) = ready() else { return };
    let root = c.sb.root().to_path_buf();
    let (d1, d2) = (root.join("d1"), root.join("d2"));
    fs::create_dir(&d1).unwrap();
    fs::create_dir(&d2).unwrap();
    let p = c.sb.path_dir();
    let joined = [&d1, &p, &d2, &d1].map(|d| d.to_string_lossy().into_owned()).join(":");
    let opts = SetupOpts { path: Some(PathBuf::from(joined)), ..SetupOpts::default() };
    let o = c.sb.setup(&c.svc, &["setup"], &opts).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    let dirs = service_dirs(&text(&c.svc.dir.join(default_name())));
    let head: Vec<String> =
        [exe_dir(&c)].into_iter().chain([&p, &d1, &d2].map(|d| d.to_string_lossy().into_owned())).collect();
    assert_eq!(dirs[..4], head[..], "{dirs:?}");
    assert!(
        dirs[4..].iter().all(|d| d.starts_with("/usr")
            || d.starts_with("/bin")
            || d.starts_with("/sbin")
            || d.starts_with("/opt/homebrew")),
        "{dirs:?}"
    );
    let unique: BTreeSet<&String> = dirs.iter().collect();
    assert_eq!(unique.len(), dirs.len(), "{dirs:?}");
}

#[test]
fn u27_the_directory_of_the_binary_comes_before_every_other_path_entry() {
    let Some(c) = ready() else { return };
    assert_eq!(run(&c, &["setup"]).status, Some(0));
    let dirs = service_dirs(&text(&c.svc.dir.join(default_name())));
    assert_eq!(dirs[0], exe_dir(&c), "{dirs:?}");
    assert_eq!(dirs[1], c.sb.path_dir().to_string_lossy(), "{dirs:?}");
}

fn only_file(c: &Ctx, label: &str) -> String {
    file_for(c, label).file_name().unwrap().to_string_lossy().into_owned()
}

/// Installs a service under `label` with the flag and checks it worked.
fn install_as(c: &Ctx, label: &str) {
    let o = run(c, &["setup", "--label", label]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
}

const OUT_USING: &str = "using the installed label";

#[test]
fn u28_a_plain_setup_reuses_the_one_installed_label_and_leaves_one_file() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains(&format!("{OUT_USING} {}", if MAC { "lily" } else { "lily.service" })), "{}", o.stdout);
    assert_eq!(listing(&c.svc.dir), [only_file(&c, "lily")]);
    assert!(!c.svc.dir.join(default_name()).exists());
    assert!(c.svc.calls().contains(&stop_call("lily")));
}

#[test]
fn u29_two_installed_services_make_a_plain_setup_refuse_and_change_nothing() {
    let Some(c) = ready() else { return };
    install_as(&c, "a");
    install_as(&c, "b");
    let before = (listing(&c.svc.dir), text(&file_for(&c, "a")), text(&file_for(&c, "b")), c.svc.calls().len());
    let o = run(&c, &["setup"]);
    assert_ne!(o.status, Some(0));
    let err = &o.stderr;
    assert!(err.contains(&only_label(&c, "a")) && err.contains(&only_label(&c, "b")), "{err}");
    assert!(err.contains("--label") && err.contains("setup --remove --label <label>"), "{err}");
    assert_eq!(err.trim().lines().count(), 1, "{err}");
    let after = (listing(&c.svc.dir), text(&file_for(&c, "a")), text(&file_for(&c, "b")), c.svc.calls().len());
    assert_eq!(before, after);
}

fn only_label(c: &Ctx, label: &str) -> String {
    if MAC { label.to_owned() } else { only_file(c, label) }
}

#[test]
fn u30_a_plain_remove_removes_the_one_installed_service() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let o = run(&c, &["setup", "--remove"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(listing(&c.svc.dir).is_empty(), "{:?}", listing(&c.svc.dir));
    assert!(c.svc.calls().contains(&stop_call("lily")) || verbs(&c).contains(&"disable".to_owned()));
}

/// The install lists the other service and says that two services fight for the daemon lock.
fn assert_warns_about(stdout: &str, c: &Ctx, label: &str) {
    let other =
        format!("another Lobstah service is installed: {} ({})", only_label(c, label), file_for(c, label).display());
    assert!(stdout.contains(&other), "{stdout}");
    assert!(
        stdout.contains("fight for the daemon lock") && stdout.contains("setup --remove --label <label>"),
        "{stdout}"
    );
}

#[test]
fn u31_the_environment_label_wins_over_the_installed_one() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let opts = SetupOpts { label_env: Some("envy".to_owned()), ..SetupOpts::default() };
    let o = c.sb.setup(&c.svc, &["setup"], &opts).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(!o.stdout.contains(OUT_USING), "{}", o.stdout);
    assert_warns_about(&o.stdout, &c, "lily");
    let want: BTreeSet<String> = [only_file(&c, "envy"), only_file(&c, "lily")].into();
    assert_eq!(listing(&c.svc.dir).into_iter().collect::<BTreeSet<_>>(), want);
}

#[test]
fn u32_the_flag_wins_over_the_environment_and_the_installed_label() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let opts = SetupOpts { label_env: Some("envy".to_owned()), ..SetupOpts::default() };
    let o = c.sb.setup(&c.svc, &["setup", "--label", "flagged"], &opts).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert_warns_about(&o.stdout, &c, "lily");
    let want: BTreeSet<String> = [only_file(&c, "flagged"), only_file(&c, "lily")].into();
    assert_eq!(listing(&c.svc.dir).into_iter().collect::<BTreeSet<_>>(), want);
}

#[test]
fn u33_a_dry_run_shows_the_installed_label_and_changes_nothing() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let before = (listing(&c.svc.dir), text(&file_for(&c, "lily")), c.svc.calls().len());
    let o = run(&c, &["setup", "--dry-run"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains(OUT_USING) && o.stdout.contains(&file_for(&c, "lily").to_string_lossy().into_owned()));
    assert_eq!(before, (listing(&c.svc.dir), text(&file_for(&c, "lily")), c.svc.calls().len()));
}

#[test]
fn u34_services_that_do_not_run_the_daemon_and_backups_are_not_counted() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let ext = if MAC { "plist" } else { "service" };
    let other = |exe: &str, args: &[&str]| unrelated_body(exe, args);
    fs::write(c.svc.dir.join(format!("com.google.keystone.agent.{ext}")), other("/x/keystone", &["-run"])).unwrap();
    fs::write(
        c.svc.dir.join(format!("lily-maintain.{ext}")),
        other("/opt/lobstah", &["maintain", "--phase", "reminders"]),
    )
    .unwrap();
    fs::write(c.svc.dir.join(format!("{}.bak", only_file(&c, "other"))), text(&file_for(&c, "lily"))).unwrap();
    let o = run(&c, &["setup"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains(OUT_USING), "{}", o.stdout);
    let files: Vec<String> = listing(&c.svc.dir).into_iter().filter(|n| n == &only_file(&c, "lily")).collect();
    assert_eq!(files.len(), 1, "{:?}", listing(&c.svc.dir));
    assert!(!c.svc.dir.join(default_name()).exists());
}

/// Text of a service file that does not run `lobstah daemon`: a plist on macOS, unit text elsewhere.
fn unrelated_body(exe: &str, args: &[&str]) -> String {
    if MAC {
        let items = std::iter::once(exe).chain(args.iter().copied()).collect::<Vec<_>>().join("</string><string>");
        let items = format!("<string>{items}</string>");
        format!("<plist><dict><key>ProgramArguments</key><array>{items}</array></dict></plist>\n")
    } else {
        format!("ExecStart=\"{exe}\" {}\n", args.join(" "))
    }
}

#[test]
fn u35_a_dry_run_with_a_named_label_lists_the_other_service_and_changes_nothing() {
    let Some(c) = ready() else { return };
    install_as(&c, "lily");
    let before = (listing(&c.svc.dir), c.svc.calls().len());
    let o = run(&c, &["setup", "--dry-run", "--label", "other"]);
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert_warns_about(&o.stdout, &c, "lily");
    assert_eq!(before, (listing(&c.svc.dir), c.svc.calls().len()));
}

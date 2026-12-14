//! Stage 10: `lobstah doctor`, a read-only check of the machine. One line per check, exit 1 when a check fails.
//! Every case runs in the sandbox with a fake `claude`, a service directory inside the sandbox and no service manager.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`. The original has no `doctor` like this one.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, DoctorOpts, Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

const LABEL: &str = "acc-doctor";
const MARKER: &str = "SECRET-MARKER-7f3a91";
const NAMES: [&str; 18] = [
    "binary",
    "config dir",
    "state dir",
    "tmux",
    "claude",
    "daemon",
    "database",
    "tmux server",
    "claude settings",
    "tmux options",
    "service",
    "PATH",
    "config",
    "identity isolation",
    "agent identity",
    "telegram",
    "search index",
    "predictions",
];
/// The Knowledge checks never fail. They need the daemon and a down daemon gives one skip line for both.
const KNOWLEDGE: [&str; 2] = ["search index", "predictions"];

struct Rig {
    sb: Sandbox,
    exe: PathBuf,
}

fn rig() -> Option<Rig> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let exe = std::fs::canonicalize(&bin).unwrap();
    let sb = common::sandbox(&bin);
    script(&sb.root().join("c").join("claude"), "echo \"2.1.0 (Claude Code)\"\n");
    symlink(&exe, sb.path_dir().join("lobstah")).unwrap();
    Some(Rig { sb, exe })
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn svc_dir(sb: &Sandbox) -> PathBuf {
    sb.root().join("svc")
}

fn service_file(sb: &Sandbox) -> PathBuf {
    let name = if cfg!(target_os = "macos") { format!("{LABEL}.plist") } else { format!("{LABEL}.service") };
    svc_dir(sb).join(name)
}

fn write_service(sb: &Sandbox, text: &str) {
    std::fs::create_dir_all(svc_dir(sb)).unwrap();
    std::fs::write(service_file(sb), text).unwrap();
}

fn opts(sb: &Sandbox) -> DoctorOpts {
    DoctorOpts { path: None, service_dir: Some(svc_dir(sb)), label_env: Some(LABEL.to_owned()) }
}

fn doctor(sb: &Sandbox) -> Output {
    sb.doctor(&["doctor"], &opts(sb)).unwrap()
}

/// A daemon runs and the service file names this binary: every check can pass.
fn healthy(r: &Rig) -> Daemon<'_> {
    write_service(&r.sb, &format!("ExecStart=\"{}\" daemon\n", r.exe.display()));
    common::started(&r.sb)
}

fn private_state(sb: &Sandbox) {
    std::fs::set_permissions(sb.root().join("s"), std::fs::Permissions::from_mode(0o700)).unwrap();
}

struct Line {
    status: String,
    name: String,
    detail: String,
}

fn lines(out: &Output) -> Vec<Line> {
    out.stdout
        .lines()
        .filter(|l| !l.starts_with("     fix: "))
        .map(|l| Line {
            status: l.get(..4).unwrap_or("").trim().to_owned(),
            name: l.get(5..23).unwrap_or("").trim().to_owned(),
            detail: l.get(23..).unwrap_or("").trim().to_owned(),
        })
        .collect()
}

fn line(out: &Output, name: &str) -> Line {
    let found = lines(out).into_iter().find(|l| l.name == name);
    assert!(found.is_some(), "no {name} line in:\n{}", out.stdout);
    found.unwrap()
}

fn status(out: &Output, name: &str) -> String {
    line(out, name).status
}

fn fix_after(out: &Output, name: &str) -> Option<String> {
    let all: Vec<&str> = out.stdout.lines().collect();
    let at = all.iter().position(|l| l.get(5..23).is_some_and(|n| n.trim() == name))?;
    all.get(at + 1)?.strip_prefix("     fix: ").map(str::to_owned)
}

fn snapshot(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, into: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect(); // no-mut: sorted in place
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("doctor-") {
                continue;
            }
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            let rel = e.path().strip_prefix(root).unwrap().display().to_string();
            into.push(format!("{rel} {} {:?} {:o}", m.len(), m.modified().unwrap(), m.permissions().mode()));
            if m.is_dir() {
                walk(&e.path(), root, into);
            }
        }
    }
    let mut all = Vec::new(); // no-mut: filled by the walk
    walk(root, root, &mut all);
    all
}

#[test]
fn d01_every_check_passes_with_a_running_daemon() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}\n{}", out.stdout, out.stderr);
    let got: Vec<String> = lines(&out).iter().map(|l| l.name.clone()).collect();
    assert_eq!(got, NAMES);
    for n in NAMES.iter().filter(|n| !["telegram", "config", "agent identity"].contains(*n) && !KNOWLEDGE.contains(*n))
    {
        assert_eq!(status(&out, n), "ok", "{n}:\n{}", out.stdout);
    }
    // A new sandbox has no search index yet, so that one check warns and gives the only fix line.
    assert_eq!(status(&out, "search index"), "warn", "{}", out.stdout);
    assert!(fix_after(&out, "search index").is_some(), "{}", out.stdout);
    assert_eq!(status(&out, "predictions"), "skip");
    // Identity is on by default and the workspace is not seeded, so it warns without a fix line.
    assert_eq!(status(&out, "agent identity"), "warn", "{}", out.stdout);
    assert_eq!(status(&out, "telegram"), "skip");
    assert_eq!(status(&out, "config"), "skip");
    assert!(line(&out, "binary").detail.contains(&r.exe.display().to_string()));
    assert!(line(&out, "config dir").detail.contains("LOBSTAH_CONFIG_DIR"), "{}", out.stdout);
    assert!(line(&out, "state dir").detail.contains("LOBSTAH_STATE_DIR"), "{}", out.stdout);
    assert!(line(&out, "daemon").detail.contains(&r.sb.socket().display().to_string()));
    assert_eq!(out.stdout.matches("fix:").count(), 1, "{}", out.stdout);
}

#[test]
fn d02_a_down_daemon_fails_with_the_fix_and_the_rest_still_run() {
    let Some(r) = rig() else { return };
    private_state(&r.sb);
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(1), "{}", out.stdout);
    assert_eq!(status(&out, "daemon"), "fail");
    assert_eq!(fix_after(&out, "daemon").as_deref(), Some("run `lobstah setup`"));
    assert_eq!(status(&out, "database"), "skip");
    assert_eq!(lines(&out).len(), NAMES.len() - 1, "{}", out.stdout);
    assert_eq!(status(&out, "search index"), "skip");
    assert_eq!(status(&out, "tmux"), "ok");
    assert_eq!(status(&out, "claude"), "ok");
    assert_eq!(status(&out, "tmux server"), "ok");
}

#[test]
fn d03_a_missing_tmux_fails_and_skips_the_server_check() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let empty = r.sb.root().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let out = r.sb.doctor(&["doctor"], &DoctorOpts { path: Some(empty), ..opts(&r.sb) }).unwrap();
    assert_eq!(out.status, Some(1), "{}", out.stdout);
    assert_eq!(status(&out, "tmux"), "fail");
    assert!(fix_after(&out, "tmux").unwrap().contains("install tmux"));
    assert_eq!(status(&out, "tmux server"), "skip");
    assert_eq!(status(&out, "claude"), "ok");
}

#[test]
fn d04_a_missing_claude_fails() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    std::fs::remove_file(r.sb.root().join("c").join("claude")).unwrap();
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(1), "{}", out.stdout);
    assert_eq!(status(&out, "claude"), "fail");
    assert!(fix_after(&out, "claude").unwrap().contains("LOBSTAH_CLAUDE_PATH"));
    assert_eq!(status(&out, "tmux"), "ok");
}

#[test]
fn d05_an_old_tmux_is_a_warning_and_exit_0() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let tmux = r.sb.path_dir().join("tmux");
    let real = std::fs::canonicalize(&tmux).unwrap();
    std::fs::remove_file(&tmux).unwrap();
    script(
        &tmux,
        &format!("if [ \"$1\" = -V ]; then echo 'tmux 3.0a'; exit 0; fi\nexec '{}' \"$@\"\n", real.display()),
    );
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "tmux"), "warn");
    assert!(line(&out, "tmux").detail.contains("3.0a"));
    assert!(fix_after(&out, "tmux").unwrap().contains("3.2"));
}

#[test]
fn d06_a_settings_file_that_names_another_binary_is_a_warning() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let file = r.sb.root().join("c").join("claude-settings.json");
    let text = std::fs::read_to_string(&file).unwrap().replace(&r.exe.display().to_string(), "/other/lobstah");
    std::fs::write(&file, text).unwrap();
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "claude settings"), "warn");
    assert_eq!(fix_after(&out, "claude settings").as_deref(), Some("restart the daemon"));
    assert_eq!(status(&out, "tmux options"), "ok");
}

#[test]
fn d07_a_missing_service_file_is_a_warning_and_exit_0() {
    let Some(r) = rig() else { return };
    let _daemon = common::started(&r.sb);
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "service"), "warn");
    assert_eq!(fix_after(&out, "service").as_deref(), Some("run `lobstah setup`"));
    assert!(!service_file(&r.sb).exists(), "doctor wrote the service file");
}

#[test]
fn d08_a_service_file_that_names_another_binary_is_a_warning() {
    let Some(r) = rig() else { return };
    let _daemon = common::started(&r.sb);
    write_service(&r.sb, "ExecStart=\"/other/lobstah\" daemon\n");
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "service"), "warn");
    assert!(line(&out, "service").detail.contains("another binary"));
    assert_eq!(fix_after(&out, "service").as_deref(), Some("run `lobstah setup`"));
}

#[test]
fn d09_a_lobstah_earlier_on_path_is_a_warning_that_names_both() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let shadow = r.sb.path_dir().join("lobstah");
    std::fs::remove_file(&shadow).unwrap();
    script(&shadow, "exit 0\n");
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "PATH"), "warn");
    let detail = line(&out, "PATH").detail;
    assert!(detail.contains(&shadow.display().to_string()), "{detail}");
    assert!(detail.contains(&r.exe.display().to_string()), "{detail}");
    assert!(fix_after(&out, "PATH").is_some());
}

#[test]
fn d10_json_is_one_array_that_parses() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let text = r.sb.doctor(&["doctor", "--json"], &opts(&r.sb)).unwrap();
    assert_eq!(text.status, Some(0), "{}", text.stdout);
    assert_eq!(text.stdout.lines().count(), 1, "{}", text.stdout);
    let v: Value = serde_json::from_str(&text.stdout).unwrap();
    let items = v.as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, NAMES);
    for i in items {
        let keys: Vec<&String> = i.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 4, "{i}");
        assert!(["ok", "warn", "fail", "skip"].contains(&i["status"].as_str().unwrap()), "{i}");
        assert!(i["detail"].is_string(), "{i}");
        assert!(i["fix"].is_null() || i["fix"].is_string(), "{i}");
    }
    let at = NAMES.iter().position(|n| *n == "telegram").unwrap();
    assert_eq!(items[at], json!({"name": "telegram", "status": "skip", "detail": items[at]["detail"], "fix": null}));
}

#[test]
fn d11_doctor_changes_nothing_and_starts_nothing() {
    let Some(r) = rig() else { return };
    {
        let _daemon = healthy(&r);
    }
    let before = snapshot(r.sb.root());
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(1), "{}", out.stdout);
    assert_eq!(before, snapshot(r.sb.root()), "the sandbox tree changed");
    assert!(!r.sb.socket().exists(), "doctor started a daemon");
    assert_ne!(r.sb.tmux(&["list-sessions"]).unwrap().status, Some(0), "a tmux server runs");
    assert!(!out.stdout.contains("Created"), "{}", out.stdout);
}

#[test]
fn d12_no_secret_or_file_content_is_printed() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    let c = r.sb.root().join("c");
    std::fs::write(c.join("token"), MARKER).unwrap();
    let settings = c.join("claude-settings.json");
    let mut value: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap(); // no-mut: add a key
    value["marker"] = json!(MARKER);
    std::fs::write(&settings, value.to_string()).unwrap();
    let conf = c.join("tmux.conf");
    std::fs::write(&conf, format!("# {MARKER} {}\n", r.exe.display())).unwrap();
    write_service(&r.sb, &format!("# {MARKER}\nExecStart=\"{}\" daemon\n", r.exe.display()));
    for args in [&["doctor"][..], &["doctor", "--json"]] {
        let out = r.sb.doctor(args, &opts(&r.sb)).unwrap();
        assert!(!out.stdout.contains(MARKER) && !out.stderr.contains(MARKER), "{}", out.stdout);
        assert_eq!(out.status, Some(0), "{}", out.stdout);
    }
    let out = doctor(&r.sb);
    for n in ["claude settings", "tmux options", "service"] {
        assert_eq!(status(&out, n), "ok", "{n}:\n{}", out.stdout);
    }
}

#[test]
fn d13_a_state_dir_with_the_wrong_mode_fails() {
    let Some(r) = rig() else { return };
    let state = r.sb.root().join("s");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = doctor(&r.sb);
    assert_eq!(out.status, Some(1), "{}", out.stdout);
    assert_eq!(status(&out, "state dir"), "fail");
    assert!(line(&out, "state dir").detail.contains("0755"), "{}", out.stdout);
    assert!(fix_after(&out, "state dir").unwrap().contains("chmod 700"));
    let mode = std::fs::metadata(&state).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "doctor changed the mode");
}

#[test]
fn d14_a_missing_state_dir_is_a_warning() {
    let Some(r) = rig() else { return };
    std::fs::remove_dir(r.sb.root().join("s")).unwrap();
    let out = doctor(&r.sb);
    assert_eq!(status(&out, "state dir"), "warn", "{}", out.stdout);
    assert!(line(&out, "state dir").detail.contains("does not exist yet"));
    assert!(!r.sb.root().join("s").exists(), "doctor made the directory");
}

#[test]
fn d15_a_claude_that_hangs_is_a_warning() {
    let Some(r) = rig() else { return };
    let _daemon = healthy(&r);
    script(&r.sb.root().join("c").join("claude"), "exec /bin/sleep 60\n");
    let start = std::time::Instant::now();
    let out = doctor(&r.sb);
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    assert_eq!(status(&out, "claude"), "warn");
    assert!(line(&out, "claude").detail.contains("timed out"), "{}", out.stdout);
}

#[test]
fn d16_the_tmux_server_line_counts_sessions() {
    let Some(r) = rig() else { return };
    r.sb.install_fake_claude().unwrap();
    let _daemon = healthy(&r);
    let cwd = r.sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    r.sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let out = doctor(&r.sb);
    let d = line(&out, "tmux server").detail;
    assert!(d.contains(&r.sb.env().iter().find(|(k, _)| k == "LOBSTAH_TMUX_SOCKET").unwrap().1), "{d}");
    assert!(d.ends_with("1 session"), "{d}");
}

const CUSTOM: &str = "acc-lily";

fn service_body(exe: &str, label: &str) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "<plist><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key>\n<array>\n<string>{exe}</string>\n<string>daemon</string>\n</array></dict></plist>\n"
        )
    } else {
        format!("ExecStart=\"{exe}\" daemon\n")
    }
}

fn custom_name(label: &str) -> String {
    if cfg!(target_os = "macos") { format!("{label}.plist") } else { format!("{label}.service") }
}

fn write_custom(sb: &Sandbox, label: &str, exe: &str) {
    std::fs::create_dir_all(svc_dir(sb)).unwrap();
    std::fs::write(svc_dir(sb).join(custom_name(label)), service_body(exe, label)).unwrap();
}

fn doctor_without_label(sb: &Sandbox) -> Output {
    let o = DoctorOpts { path: None, service_dir: Some(svc_dir(sb)), label_env: None };
    sb.doctor(&["doctor"], &o).unwrap()
}

#[test]
fn d17_a_service_under_a_custom_label_is_ok_and_names_its_file_and_label() {
    let Some(r) = rig() else { return };
    write_custom(&r.sb, CUSTOM, &r.exe.display().to_string());
    let out = doctor_without_label(&r.sb);
    assert_eq!(status(&out, "service"), "ok", "{}", out.stdout);
    let d = line(&out, "service").detail;
    assert!(d.contains(&custom_name(CUSTOM)) && d.contains(CUSTOM), "{d}");
}

#[test]
fn d18_two_services_warn_with_both_files_and_no_setup_command_that_adds_a_job() {
    let Some(r) = rig() else { return };
    write_custom(&r.sb, "acc-one", &r.exe.display().to_string());
    write_custom(&r.sb, "acc-two", &r.exe.display().to_string());
    let out = doctor_without_label(&r.sb);
    assert_eq!(status(&out, "service"), "warn", "{}", out.stdout);
    let d = line(&out, "service").detail;
    assert!(d.contains(&custom_name("acc-one")) && d.contains(&custom_name("acc-two")), "{d}");
    let fix = fix_after(&out, "service").unwrap();
    assert!(fix.contains("--label") && fix.contains("setup --remove --label <label>"), "{fix}");
    assert!(!fix.contains("run `lobstah setup`"), "{fix}");
}

#[test]
fn d19_one_service_that_names_another_binary_gets_a_fix_with_its_label() {
    let Some(r) = rig() else { return };
    write_custom(&r.sb, CUSTOM, "/other/lobstah");
    let out = doctor_without_label(&r.sb);
    assert_eq!(status(&out, "service"), "warn", "{}", out.stdout);
    assert!(line(&out, "service").detail.contains("another binary"));
    let want = if cfg!(target_os = "macos") { CUSTOM.to_owned() } else { custom_name(CUSTOM) };
    assert_eq!(fix_after(&out, "service"), Some(format!("run `lobstah setup --label {want}`")));
}

#[test]
fn d20_the_environment_label_wins_over_the_services_found() {
    let Some(r) = rig() else { return };
    write_custom(&r.sb, "acc-one", &r.exe.display().to_string());
    write_custom(&r.sb, "acc-two", &r.exe.display().to_string());
    let out = doctor(&r.sb);
    assert_eq!(status(&out, "service"), "warn", "{}", out.stdout);
    assert!(line(&out, "service").detail.contains("does not exist"), "{}", out.stdout);
    let fix = fix_after(&out, "service").unwrap_or_default();
    assert!(fix.starts_with("unset LOBSTAH_SERVICE_LABEL") && fix.contains("setup --remove --label <label>"), "{fix}");
    assert!(!fix.contains("run `lobstah setup`"), "{fix}");
    let d = line(&out, "service").detail;
    assert!(d.contains(&custom_name("acc-one")) && d.contains(&custom_name("acc-two")), "{d}");
}

#[test]
fn d21_a_service_with_the_default_name_is_still_found_with_no_label_set() {
    let Some(r) = rig() else { return };
    let (label, file) = if cfg!(target_os = "macos") {
        ("com.lobstah.daemon", "com.lobstah.daemon.plist")
    } else {
        ("lobstah", "lobstah.service")
    };
    std::fs::create_dir_all(svc_dir(&r.sb)).unwrap();
    std::fs::write(svc_dir(&r.sb).join(file), service_body(&r.exe.display().to_string(), label)).unwrap();
    let out = doctor_without_label(&r.sb);
    assert_eq!(status(&out, "service"), "ok", "{}", out.stdout);
}

#[test]
fn d22_the_environment_label_with_a_missing_file_and_one_service_found_says_to_set_that_label() {
    let Some(r) = rig() else { return };
    write_custom(&r.sb, CUSTOM, &r.exe.display().to_string());
    let out = doctor(&r.sb);
    assert_eq!(status(&out, "service"), "warn", "{}", out.stdout);
    let want = if cfg!(target_os = "macos") { CUSTOM.to_owned() } else { custom_name(CUSTOM) };
    assert_eq!(fix_after(&out, "service"), Some(format!("set LOBSTAH_SERVICE_LABEL to {want}")));
}

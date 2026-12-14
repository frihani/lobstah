//! Stage 27: the Telegram config, the token file and the `doctor` checks, against a fake Bot API on loopback.
//! The token is a made-up value. Every case sets `LOBSTAH_TELEGRAM_API_BASE`, so nothing leaves the machine.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{DoctorOpts, FakeBot, Output, Reply, Sandbox};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

const LABEL: &str = "acc-telegram";
const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const ME: &str = r#"{"ok":true,"result":{"id":7,"is_bot":true,"username":"fake_bot","extra":1}}"#;
const ENABLED: &str = "telegram:\n  enabled: true\n  poll: false\n  user_id: 11\n  chat_id: 22\n";

struct Rig {
    sb: Sandbox,
    exe: PathBuf,
}

fn rig(base: Option<&str>) -> Option<Rig> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let exe = std::fs::canonicalize(&bin).unwrap();
    let mut sb = common::sandbox(&bin); // no-mut: the base is added when given
    if let Some(b) = base {
        sb = sb.with_telegram_api_base(b);
    }
    let claude = sb.root().join("c").join("claude");
    std::fs::write(&claude, "#!/bin/sh\necho \"2.1.0 (Claude Code)\"\n").unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&exe, sb.path_dir().join("lobstah")).unwrap();
    std::fs::set_permissions(sb.root().join("s"), std::fs::Permissions::from_mode(0o700)).unwrap();
    Some(Rig { sb, exe })
}

fn config(sb: &Sandbox, text: &str) {
    std::fs::write(sb.root().join("c").join("config.yaml"), text).unwrap();
}

fn token_file(sb: &Sandbox, mode: u32) -> PathBuf {
    let path = sb.root().join("c").join("token");
    std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn doctor(r: &Rig) -> Output {
    let svc = r.sb.root().join("svc");
    std::fs::create_dir_all(&svc).unwrap();
    let name = if cfg!(target_os = "macos") { format!("{LABEL}.plist") } else { format!("{LABEL}.service") };
    std::fs::write(svc.join(name), format!("ExecStart=\"{}\" daemon\n", r.exe.display())).unwrap();
    let opts = DoctorOpts { path: None, service_dir: Some(svc), label_env: Some(LABEL.to_owned()) };
    r.sb.doctor(&["doctor"], &opts).unwrap()
}

fn telegram_lines(out: &Output) -> Vec<String> {
    out.stdout
        .lines()
        .filter(|l| l.starts_with("ok   telegram") || l.starts_with("fail telegram") || l.starts_with("skip telegram"))
        .map(str::to_owned)
        .collect()
}

fn fix_lines(out: &Output) -> String {
    out.stdout.lines().filter(|l| l.starts_with("     fix: ")).collect::<Vec<_>>().join("\n")
}

fn bot(reply: Reply) -> FakeBot {
    FakeBot::start(vec![reply]).unwrap()
}

/// Every regular file under `dir` that holds the token, except `skip`.
fn files_with_token(dir: &Path, skip: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new(); // no-mut: filled while walking
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(files_with_token(&path, skip));
        } else if kind.is_file() && path != skip {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if String::from_utf8_lossy(&bytes).contains(TOKEN) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn t01_get_me_works_and_doctor_exits_zero() {
    let fake = bot(Reply::new("getMe", 200, ME));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    token_file(&r.sb, 0o600);
    let _daemon = common::started(&r.sb);
    let out = doctor(&r);
    println!("{}", out.stdout);
    let lines = telegram_lines(&out);
    assert!(
        lines.iter().any(|l| l.starts_with("ok   telegram") && l.contains("token valid, bot fake_bot")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("user_id and chat_id are set")), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.starts_with("skip telegram") && l.contains("not checked in this version")),
        "{lines:?}"
    );
    assert_eq!(out.status, Some(0), "{}", out.stdout);
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!((calls[0].path.as_str(), calls[0].body.as_str()), ("/bot<token>/getMe", "{}"));
}

#[test]
fn t02_a_loose_mode_fails_with_the_path_and_the_mode_and_makes_no_call() {
    let fake = bot(Reply::new("getMe", 200, ME));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    let path = token_file(&r.sb, 0o644);
    let out = doctor(&r);
    println!("{}", out.stdout);
    let lines = telegram_lines(&out);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("fail telegram") && l.contains(path.to_str().unwrap()) && l.contains("0644")),
        "{lines:?}"
    );
    assert!(fix_lines(&out).contains("chmod 600"));
    assert_eq!(out.status, Some(1));
    assert!(fake.calls().is_empty());
}

#[test]
fn t03_a_missing_token_file_fails_with_a_fix() {
    let fake = bot(Reply::new("getMe", 200, ME));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    let out = doctor(&r);
    println!("{}", out.stdout);
    assert!(telegram_lines(&out).iter().any(|l| l.starts_with("fail telegram") && l.contains("does not exist")));
    assert!(fix_lines(&out).contains("chmod 600"));
    assert_eq!(out.status, Some(1));
    assert!(fake.calls().is_empty());
}

#[test]
fn t04_a_401_prints_the_rejected_line_and_no_url() {
    let fake = bot(Reply::new("getMe", 401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    token_file(&r.sb, 0o600);
    let out = doctor(&r);
    println!("{}", out.stdout);
    assert!(
        telegram_lines(&out).iter().any(|l| l.starts_with("fail telegram") && l.contains("token rejected by Telegram"))
    );
    assert!(!out.stdout.contains("http://") && !out.stdout.contains("127.0.0.1") && !out.stderr.contains("127.0.0.1"));
    assert_eq!(out.status, Some(1));
}

#[test]
fn t05_the_base_url_policy_holds_in_the_binary() {
    for bad in ["http://example.com", "http://localhost:1", "https://api.telegram.org", "http://127.0.0.1"] {
        let Some(r) = rig(Some(bad)) else { return };
        config(&r.sb, ENABLED);
        token_file(&r.sb, 0o600);
        let out = doctor(&r);
        let lines = telegram_lines(&out);
        assert!(
            lines.iter().any(|l| l.starts_with("fail telegram") && l.contains("LOBSTAH_TELEGRAM_API_BASE must be")),
            "{bad}: {lines:?}"
        );
        assert!(!out.stdout.contains("example.com") && !out.stdout.contains("localhost"), "{bad}");
        assert_eq!(out.status, Some(1));
    }
    let fake = bot(Reply::new("getMe", 200, ME));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    token_file(&r.sb, 0o600);
    assert!(telegram_lines(&doctor(&r)).iter().any(|l| l.contains("token valid")));
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn t06_the_token_appears_only_in_the_token_file() {
    let fake = bot(Reply::new("getMe", 200, ME));
    let Some(r) = rig(Some(&fake.base())) else { return };
    config(&r.sb, ENABLED);
    let path = token_file(&r.sb, 0o600);
    let out = {
        let _daemon = common::started(&r.sb);
        doctor(&r)
    };
    let json = r.sb.doctor(&["doctor", "--json"], &DoctorOpts::default()).unwrap();
    for text in [&out.stdout, &out.stderr, &json.stdout, &json.stderr] {
        assert!(!text.contains(TOKEN));
    }
    assert!(files_with_token(r.sb.root(), &path).is_empty(), "{:?}", files_with_token(r.sb.root(), &path));
    assert!(fake.calls().iter().all(|c| !c.body.contains(TOKEN) && !c.path.contains(TOKEN)));
}

#[test]
fn t07_disabled_prints_the_skip_line() {
    let Some(r) = rig(None) else { return };
    config(&r.sb, "telegram:\n  enabled: false\n  user_id: 11\n");
    let out = doctor(&r);
    assert_eq!(telegram_lines(&out), ["skip telegram           disabled"], "{}", out.stdout);
}

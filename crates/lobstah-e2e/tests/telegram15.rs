//! Stage 40: the Telegram step of `lobstah setup` (SPEC 60) against a fake Bot API on loopback.
//! The token is a made-up value built from parts. Each case runs `setup` in a sandbox with a fake service manager.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Output, Reply, Sandbox, SetupOpts};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const SECRET: &str = "SECRETPART";
const ME: &str = r#"{"ok":true,"result":{"id":1,"is_bot":true,"username":"lobbot"}}"#;
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const CONFIG_TAIL: &str = "  poll: true # keep this\n";

fn token() -> String {
    format!("123456:{SECRET}{}", "x".repeat(30))
}

fn text(id: i64, user: i64, bot: bool, chat: i64, body: &str) -> Value {
    json!({"update_id": id, "message": {"message_id": 1, "from": {"id": user, "is_bot": bot}, "chat": {"id": chat}, "text": body}})
}

fn updates(items: &[Value]) -> Reply {
    Reply::new("getUpdates", 200, &json!({"ok": true, "result": items}).to_string()).times(1)
}

struct Run {
    sb: Sandbox,
    fake: FakeBot,
    out: Output,
    config: PathBuf,
    token_file: PathBuf,
    before: String,
}

/// `mode` is (stdin counts as a terminal, the machine is already set up).
fn run_with(me: Reply, first: &[Value], stdin: &str, mode: (bool, bool)) -> Option<Run> {
    go(&["setup"], me, first, stdin, mode)
}

fn go(args: &[&str], me: Reply, first: &[Value], stdin: &str, mode: (bool, bool)) -> Option<Run> {
    go_with(CONFIG_TAIL, args, me, first, (stdin, mode))
}

/// `tail` is the last config line of the `telegram:` block before the run.
fn go_with(
    tail: &str,
    args: &[&str],
    me: Reply,
    first: &[Value],
    (stdin, (tty, set_up)): (&str, (bool, bool)),
) -> Option<Run> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        return None;
    }
    // Names a helper this file does not use, so the shared module has no dead code here.
    let _shared: fn(&Sandbox) -> lobstah_e2e::Daemon<'_> = common::started;
    let fake = FakeBot::start(vec![me, updates(first), Reply::new("getUpdates", 200, EMPTY).held(100)]).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_env("LOBSTAH_SETUP_WINDOW_MS", "600");
    let sb = if tty { sb.with_env("LOBSTAH_SETUP_ASSUME_TTY", "1") } else { sb };
    let svc = sb.service_box().unwrap();
    fs::write(sb.path_dir().join("claude"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(sb.path_dir().join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    let config = sb.root().join("c").join("config.yaml");
    let token_file = sb.root().join("c").join("token");
    let ids = if set_up { "  enabled: true\n  user_id: 7\n  chat_id: 22\n" } else { "" };
    let before = format!("telegram:\n{ids}  token_file: {}\n{tail}", token_file.display());
    fs::write(&config, &before).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o640)).unwrap();
    if set_up {
        fs::write(&token_file, format!("{}\n", token())).unwrap();
        fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let out = sb.setup_input(&svc, args, &SetupOpts::default(), Some(stdin)).unwrap();
    Some(Run { sb, fake, out, config, token_file, before })
}

fn run(me: Reply, first: &[Value], stdin: &str) -> Option<Run> {
    run_with(me, first, stdin, (true, false))
}

fn kept(r: &Run) {
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
    assert!(!methods(r).iter().any(|m| m == "getUpdates"), "{:?}", methods(r));
}

#[test]
fn u10_a_non_interactive_run_leaves_a_set_up_machine_alone() {
    let Some(r) = run_with(me_ok(), &[], "", (false, true)) else { return };
    assert!(!failed(&r.out), "{:?} {}", r.out.status, r.out.stderr);
    assert!(methods(&r).is_empty(), "{:?}", methods(&r));
    assert!(!r.out.stdout.contains("Telegram") && !r.out.stdout.contains("Bot token"), "{}", r.out.stdout);
    assert!(!r.out.stderr.contains("Telegram"), "{}", r.out.stderr);
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
}

#[test]
fn the_flag_skips_the_step_even_with_the_interactive_knob() {
    let Some(r) = go(&["setup", "--non-interactive"], me_ok(), &[], &answers("y"), (true, true)) else { return };
    assert!(!failed(&r.out), "{:?} {}", r.out.status, r.out.stderr);
    assert!(!r.out.stdout.contains("Telegram") && !r.out.stdout.contains("Bot token"), "{}", r.out.stdout);
    assert!(!r.out.stdout.contains("Change it?") && !r.out.stderr.contains("Telegram"), "{}", r.out.stderr);
    assert!(methods(&r).is_empty(), "{:?}", methods(&r));
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
}

/// The token directory holds no temp copy and no token file.
fn no_token_files(r: &Run) {
    let dir = r.token_file.parent().unwrap();
    let names: Vec<String> =
        fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.starts_with(".telegram.token")), "{names:?}");
    assert!(!r.token_file.exists(), "{names:?}");
}

#[test]
fn end_of_input_at_press_enter_leaves_no_token_file() {
    let Some(r) = run(me_ok(), &[], &format!("{}\n", token())) else { return };
    assert!(r.out.stderr.contains("Telegram setup did not finish: input ended"), "{}", r.out.stderr);
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
    no_token_files(&r);
}

#[test]
fn a_polling_daemon_stops_the_step_before_any_prompt() {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        return;
    }
    let fake = FakeBot::start(vec![me_ok(), Reply::new("getUpdates", 200, EMPTY).held(100)]).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_env("LOBSTAH_SETUP_ASSUME_TTY", "1");
    let token_file = sb.root().join("c").join("token");
    fs::write(&token_file, format!("{}\n", token())).unwrap();
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    let config = sb.root().join("c").join("config.yaml");
    let before = format!(
        "telegram:\n  enabled: true\n  poll: true\n  user_id: 7\n  chat_id: 22\n  token_file: {}\n",
        token_file.display()
    );
    fs::write(&config, &before).unwrap();
    fs::write(sb.path_dir().join("claude"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(sb.path_dir().join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    let svc = sb.service_box().unwrap();
    let _daemon = common::started(&sb);
    let out = sb.setup_input(&svc, &["setup"], &SetupOpts::default(), Some(&answers("y"))).unwrap();
    let shown = format!("{:?} {} {}", out.status, out.stdout, out.stderr);
    assert!(out.stdout.contains("The daemon is polling Telegram now. Stop the daemon first"), "{shown}");
    assert!(out.stdout.contains("`lobstah setup --remove` stops it and removes the service."), "{}", out.stdout);
    assert!(out.stdout.contains("The Telegram settings are unchanged."), "{}", out.stdout);
    assert!(!out.stdout.contains("Change it?") && !out.stdout.contains("Bot token"), "{}", out.stdout);
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    // The daemon itself calls getMe, getUpdates and setMyCommands, so these calls cannot be told apart from setup's here.
    let calls: Vec<String> = fake.calls().into_iter().map(|c| c.method).collect();
    assert!(calls.iter().all(|m| m == "getMe" || m == "getUpdates" || m == "setMyCommands"), "{calls:?}");
}

#[test]
fn u11_end_of_input_at_the_first_prompt_changes_nothing() {
    let Some(r) = run_with(me_ok(), &[], "", (true, true)) else { return };
    assert!(r.out.stderr.contains("Telegram setup did not finish: input ended"), "{}", r.out.stderr);
    kept(&r);
}

#[test]
fn u12_enter_at_change_it_keeps_the_files() {
    let Some(r) = run_with(me_ok(), &[], "\n", (true, true)) else { return };
    assert!(r.out.stdout.contains("user 7 in chat 22. Change it? [y/N]: "), "{}", r.out.stdout);
    assert!(r.out.stdout.contains("Telegram settings are unchanged."), "{}", r.out.stdout);
    kept(&r);
    assert!(fs::read_to_string(&r.token_file).unwrap().contains(SECRET));
    assert_eq!(fs::metadata(&r.token_file).unwrap().permissions().mode() & 0o777, 0o600);
}

fn me_ok() -> Reply {
    Reply::new("getMe", 200, ME)
}

fn methods(r: &Run) -> Vec<String> {
    r.fake.calls().into_iter().map(|c| c.method).collect()
}

fn failed(o: &Output) -> bool {
    !matches!(format!("{:?}", o.status).as_str(), "0" | "Some(0)")
}

fn answers(last: &str) -> String {
    format!("{}\n\n{last}\n", token())
}

#[test]
fn start_is_shown_and_after_y_the_ids_are_written() {
    let Some(r) = run(me_ok(), &[text(1, 7, false, 22, "/start")], &answers("y")) else { return };
    assert!(r.out.stdout.contains("Connected to @lobbot"), "{}", r.out.stdout);
    assert!(r.out.stdout.contains("Detected user 7 in chat 22."), "{}", r.out.stdout);
    let config = fs::read_to_string(&r.config).unwrap();
    assert!(config.contains("  user_id: 7\n") && config.contains("  chat_id: 22\n"), "{config}");
    assert!(config.contains("  enabled: true\n") && config.contains(CONFIG_TAIL), "{config}");
    // The existing `poll: true` line keeps its comment and is the only poll line.
    assert_eq!(config.matches("poll:").count(), 1, "{config}");
    assert!(r.out.stdout.contains("Polling starts when the daemon restarts."), "{}", r.out.stdout);
    assert!(!r.out.stdout.contains("by hand") && !r.out.stderr.contains("by hand"), "{}", r.out.stdout);
    assert_eq!(fs::metadata(&r.config).unwrap().permissions().mode() & 0o777, 0o640);
    // u4: the token is only in the token file, and that file is 0600.
    assert!(fs::read_to_string(&r.token_file).unwrap().contains(SECRET));
    assert_eq!(fs::metadata(&r.token_file).unwrap().permissions().mode() & 0o777, 0o600);
    for seen in [&r.out.stdout, &r.out.stderr, &config] {
        assert!(!seen.contains(SECRET));
    }
    // u9: no message to anyone, no topic delete.
    let m = methods(&r);
    assert!(!m.iter().any(|x| x == "sendMessage" || x == "deleteForumTopic"), "{m:?}");
    assert!(r.sb.root().exists());
}

/// The rig runs no daemon after setup, so this case asserts on the written config only.
#[test]
fn after_y_poll_false_becomes_true_with_no_hand_edit() {
    let first = [text(1, 7, false, 22, "/start")];
    let Some(r) = go_with("  poll: false\n", &["setup"], me_ok(), &first, (&answers("y"), (true, false))) else {
        return;
    };
    let config = fs::read_to_string(&r.config).unwrap();
    assert!(config.contains("  poll: true\n"), "{config}");
    assert!(!config.contains("poll: false"), "{config}");
    assert_eq!(config.matches("poll:").count(), 1, "{config}");
    assert!(!config.contains("permission_cards"), "{config}");
    assert!(r.out.stdout.contains("Polling starts when the daemon restarts."), "{}", r.out.stdout);
}

#[test]
fn n_leaves_poll_false_as_it_was() {
    let first = [text(1, 7, false, 22, "/start")];
    let Some(r) = go_with("  poll: false\n", &["setup"], me_ok(), &first, (&answers("n"), (true, false))) else {
        return;
    };
    let config = fs::read_to_string(&r.config).unwrap();
    assert_eq!(config, r.before);
    assert!(config.contains("  poll: false\n"), "{config}");
}

#[test]
fn n_writes_nothing() {
    let Some(r) = run(me_ok(), &[text(1, 7, false, 22, "/start")], &answers("n")) else { return };
    assert!(r.out.stdout.contains("Not authorized. Nothing was changed."), "{}", r.out.stdout);
    let config = fs::read_to_string(&r.config).unwrap();
    assert_eq!(config, r.before);
    assert!(!r.token_file.exists());
    assert!(!r.out.stdout.contains(SECRET) && !r.out.stderr.contains(SECRET));
    no_token_files(&r);
}

#[test]
fn the_first_start_wins_over_earlier_and_later_updates() {
    let batch = vec![
        text(1, 5, false, 9, "hello"),
        text(2, 6, true, 9, "/start"),
        text(3, 7, false, 22, "/start@lobbot"),
        text(4, 8, false, 33, "/start"),
    ];
    let Some(r) = run(me_ok(), &batch, &answers("y")) else { return };
    assert!(r.out.stdout.contains("Detected user 7 in chat 22."), "{}", r.out.stdout);
    let config = fs::read_to_string(&r.config).unwrap();
    assert!(config.contains("  user_id: 7\n") && config.contains("  chat_id: 22\n"), "{config}");
    // The sandbox path in the config can hold "33" by chance, so compare whole lines.
    assert!(!config.lines().any(|l| l == "  chat_id: 33" || l == "  user_id: 8"), "{config}");
}

#[test]
fn a_refused_token_writes_nothing() {
    let refused = Reply::new("getMe", 401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#);
    let Some(r) = run(refused, &[], &answers("y")) else { return };
    assert!(!failed(&r.out), "{:?} {}", r.out.status, r.out.stderr);
    assert!(
        r.out.stderr.contains("lobstah: Telegram setup did not finish: that token was refused"),
        "{}",
        r.out.stderr
    );
    assert!(r.out.stdout.contains("wrote "), "the service step still runs: {}", r.out.stdout);
    assert!(!r.out.stdout.contains("Connected to") && !r.out.stderr.contains(SECRET));
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
    assert!(!r.token_file.exists());
    assert!(!methods(&r).iter().any(|m| m == "getUpdates"));
}

#[test]
fn no_start_in_the_window_writes_nothing() {
    let Some(r) = run(me_ok(), &[], &answers("y")) else { return };
    assert!(r.out.stderr.contains("Telegram setup did not finish: no /start arrived in time"), "{}", r.out.stderr);
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
    no_token_files(&r);
}

#[test]
fn an_empty_token_answer_skips_telegram() {
    let Some(r) = run(me_ok(), &[], "\n") else { return };
    assert!(r.out.stdout.contains("Skipped. The desktop works without Telegram."), "{}", r.out.stdout);
    assert!(methods(&r).is_empty());
    assert_eq!(fs::read_to_string(&r.config).unwrap(), r.before);
}

#[test]
fn a_token_file_with_a_wide_mode_is_refused_by_path_and_mode() {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        return;
    }
    let fake = FakeBot::start(vec![me_ok()]).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_env("LOBSTAH_SETUP_ASSUME_TTY", "1");
    let svc = sb.service_box().unwrap();
    fs::write(sb.path_dir().join("claude"), "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(sb.path_dir().join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    let file = sb.root().join("c").join("token");
    fs::write(&file, format!("{}\n", token())).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(sb.root().join("c").join("config.yaml"), format!("telegram:\n  token_file: {}\n", file.display()))
        .unwrap();
    let out = sb.setup_input(&svc, &["setup"], &SetupOpts::default(), Some("\n")).unwrap();
    assert!(out.stderr.contains("has mode 0644, it must be 0600") && out.stderr.contains("token"), "{}", out.stderr);
    assert!(!out.stderr.contains(SECRET) && !out.stdout.contains(SECRET));
    assert!(fake.calls().is_empty());
}
